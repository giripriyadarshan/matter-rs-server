# Keep the python-matter-server Certificate Chain Recognizable When Migrating the Legacy Data Store

Status: closed
Type: task
Blocked by: 32

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at 7417a0d by [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) ([research 04](../research/04-python-matter-server-legacy-data-formats.md), finding F2); re-checked at af17b39 with upstream `matter-rs@d7d3ae3`.

First-start Legacy Data Store migration keeps the python-matter-server CA keys, but it writes a new RCAC and ICAC. Their key identifiers, subject DNs, serial numbers, and validity differ from the certificates python-matter-server issued and every commissioned device holds. A device that python-matter-server commissioned therefore cannot chain the migrated controller's NOC to its trusted root.

**What devices hold** ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 2.3, CHIP SDK `v1.4.2.0`):
- The RCAC subject is `matter-rcac-id=1` only, and the ICAC subject is `matter-icac-id=2`.
- Serial 1, valid from 2021-01-01 to 2030-12-30.
- Each SKI is the SHA-1 of the 65-byte public key (SDK `src/credentials/GenerateChipX509Cert.cpp:88`, `:114`), and the ICAC AKI is the RCAC SKI.
- `chip.json` holds them as X.509 DER (`ExampleCARootCert1`, `ExampleCAIntermediateCert1`) and as Matter TLV (`f/<idx>/r`, `f/<idx>/i`).

**What migration writes at af17b39:**
- **RCAC.** `LegacyDataInjector::inject_fabric_credentials` (`crates/rs-matter-ws-controller/src/legacy.rs:1849`) builds it with `Cac::from_secret_key(fabric_cfg.rcac_id, Some(fabric_cfg.fabric_id), ...)` (lines 1859-1866) and `CertValidity::default_operational()` (line 1854).
  - That validity runs from Matter epoch 700000000 to 1331152000, that is 2022-03-07 to 2042-03-07 (upstream `crates/rs-matter-controller/src/authority.rs:70-75`).
  - Upstream `Cac::from_secret_key` (`src/rs_matter.rs:1216`) uses `rcac_id.to_be_bytes()` as the serial.
- **ICAC.** Built with `CertBuilder::build` and `fabric_id: Some(fabric_cfg.fabric_id)` (lines 1890-1903).
- **Controller NOC.** The rotated NOC is signed by that ICAC (line 1960).
- **Key identifiers.** Upstream `CertBuilder::build` (`src/rs_matter.rs:1068`) derives both key identifiers with `compute_key_identifier` (lines 1097-1098). That function is SHA-256 truncated to 20 bytes (lines 337-342), not SHA-1.
- **The TLV certificates read from `chip.json` lose their key identifiers too.**
  - `decode_chip_spec_tlv_cert` (`legacy.rs:1313`) reads extension tag 2 as the subject key identifier and tag 3 as the authority key identifier (lines 1400-1432).
  - In the Matter certificate TLV, tag 1 is basic constraints, 2 key usage, 3 extended key usage, 4 subject key identifier, and 5 authority key identifier (SDK `src/credentials/CHIPCert.h:81-86`).
  - The real identifiers are never read. The decoder then derives the SKID with `compute_key_identifier` and sets the AKID to that same value (lines 1477-1478).
- **The X.509 certificates read from `chip.json` lose them as well.**
  - Upstream `convert_x509_der_to_matter_tlv` (`src/rs_matter.rs:982-1015`) accepts only the facade's wrapper (`X509_MATTER_DER_MAGIC`, line 634, checked at line 992), so real DER falls back to `decode_asn1_der_matter_cert` (`legacy.rs:1494`).
  - That fallback scans for Matter OIDs, derives the SKID (line 1559), zeroes the signature, and substitutes default validity.

**Observed on 2026-11-10 at af17b39.** Input: the matterjs-server fixture `chip.json`, a file in python-matter-server's format, reformatted to a 2-space indent ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 4). The SDK column comes from Python `cryptography`; the migrated column is decoded with upstream `DecodedMatterCert::decode_tlv`.

| Field | SDK certificate in `chip.json` | Migrated certificate |
|---|---|---|
| RCAC subject | `matter-rcac-id=1` | `rcac_id` 1, `fabric_id` 2 |
| RCAC SKI | `f4faa7ddc928671bee0fab4d69c0e9ebc5d84746` | `6ddcbb3e7c578bc5fef2766e343154a5aacde1f9` |
| RCAC serial | `01` | `0000000000000001` |
| RCAC validity | 2021-01-01 to 2030-12-30 | 2022-03-07 to 2042-03-07 |
| ICAC subject | `matter-icac-id=2` | `icac_id` 2, `fabric_id` 2 |
| ICAC SKI | `b9fb3ceff193c69c8f660b7c07f6fab5d099f096` | `3d01f3e432030a69dd0f8a09f39f37fa3312c952` |
| ICAC AKI | `f4faa7ddc928671bee0fab4d69c0e9ebc5d84746` | `6ddcbb3e7c578bc5fef2766e343154a5aacde1f9` |
| `f/1/i` as parsed by `ChipConfigData` | AKI `f4faa7dd...` | AKID `3d01f3e4...`, its own SKID |

A file written by python-matter-server 8.1.2 itself gives the same pattern (research 04, section 5.3).

**Why devices reject the chain.** CHIP chain validation looks for the issuer whose subject DN equals the certificate's issuer DN and whose SKID equals its AKID (SDK `src/credentials/CHIPCert.cpp:406`, `:437-445`). It verifies signatures over the X.509 TBS. A device commissioned by python-matter-server looks for a root with SKID `6ddcbb3e...` but holds `f4faa7dd...`, so CASE fails.

User-visible impact:

- **Today the problem is latent.** The `VirtualFabricNetwork` does not validate certificate chains the way a device does, so every test passes.
- **Once CASE runs against real devices, every device the user commissioned with python-matter-server becomes unreachable after migration.** That is every device of a migrated installation. Nothing in the migration report or the logs says so.
- **Newly commissioned devices receive the re-minted RCAC**, whose subject DN and key identifier differ from the old devices' RCAC. Device-to-device CASE between old and new devices (bindings) can fail as well.
- **matterjs-server keeps the existing RCAC and ICAC** and signs only a new NOC under them ([research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md) section 2.1, item 5).

Reproduce at af17b39 (checked on 2026-11-10):

1. Download the public fixture into a scratch directory under `target/`. Cite it, never commit it:
   `curl -o <scratch>/chip.json https://raw.githubusercontent.com/matter-js/matterjs-server/0bd06f222a3d51415980022c5f207705de57b8aa/packages/matter-server/test/converter/fixtures/chip.json`
2. In a scratch test that depends on `rs-matter-ws-controller` and `rs-matter-controller` by path:
   - call `ChipConfigData::load(<scratch>/chip.json)`, then `select_fabric(4939, 2)`;
   - call `LegacyDataInjector::inject_fabric_credentials(&MemoryControllerStore::new(), &PlaintextSeal::new_for_testing(), &fabric)`;
   - decode the returned `FabricMetadataRecord`'s `rcac_tlv` and `icac_tlv` with `DecodedMatterCert::decode_tlv`, and decode `fabrics[&1].icac_tlv` the same way.
3. Read SKI, AKI, subject, serial, and validity of `ExampleCARootCert1` and `ExampleCAIntermediateCert1` with Python `cryptography` (`x509.load_der_x509_certificate` on the base64-decoded values). Compare with the table.

### What this repository can fix, and what needs upstream

**In this repository** (`legacy.rs`, no upstream change):

1. **TLV decoder.** In `decode_chip_spec_tlv_cert`, read the subject key identifier from extension tag 4 and the authority key identifier from tag 5, and keep tags 1 to 3 as basic constraints, key usage, and extended key usage. Never derive an authority key identifier from the certificate's own key.
2. **DER decoder.** In `decode_asn1_der_matter_cert`, read the SubjectKeyIdentifier (OID 2.5.29.14) and AuthorityKeyIdentifier (2.5.29.35) extensions, the serial, the validity, and the subject from the DER instead of deriving or defaulting them. Keep the signature. `find_x509_skid_extension` (`crates/rs-matter-ws-controller/src/loaders.rs:776`, from [ticket 18](18-fix-x509-skid-lookup-when-last-extension.md)) already walks the DER to the extensions.
3. **Re-minted subjects.** Re-mint with the python-matter-server subjects: pass `None` instead of `Some(fabric_cfg.fabric_id)` for the RCAC and ICAC (`legacy.rs:1861`, `:1894`).
4. **Make the gap visible.** While the key identifiers still differ, migration logs a warning, and `LegacyMigrationReport` records the python-matter-server RCAC SKI next to the migrated RCAC SKID.

**Upstream** (`matter-rs`, read-only from here; prepare the issue text, do not change upstream):

1. **Key identifier hash.** `compute_key_identifier` (`src/rs_matter.rs:337-342`) hashes with SHA-256. The Matter specification and the CHIP SDK use SHA-1 over the 65-byte public key, so no certificate upstream issues can chain to one the SDK issued.
2. **No explicit key identifiers.** `CertBuilder::build` (`src/rs_matter.rs:1068-1110`) derives the subject and authority key identifiers itself, so an ICAC or NOC cannot carry an AKID equal to an existing RCAC's SKI.
3. **No real certificates in the Fabric chain.**
   - `CertRef::verify_signed_by` (`src/rs_matter.rs:965-978`) checks signatures over upstream's TLV TBS (`encode_tbs_tlv`, line 670), not over the X.509 TBS that the SDK signs. `convert_x509_der_to_matter_tlv` accepts only the facade wrapper.
   - `SelfManagedAuthority::from_metadata` (`src/authority.rs:488`) requires `cac.rcac_tlv() == meta.rcac_tlv` (line 499) and verifies the RCAC (line 506) and the ICAC (line 530) with that TBS.
   - A python-matter-server RCAC or ICAC therefore cannot become the Fabric's chain, which is why migration re-mints at all.

Until upstream changes, items 1 to 4 make the migrated chain match what devices hold in every field this repository controls and make the gap visible. They do not make the key identifiers or signatures acceptable to a device.

**Fixture set first.** The acceptance tests need certificates the CHIP SDK wrote, with key identifiers derived independently of the code under test. [Ticket 32](32-real-format-python-matter-server-fixture-set.md) provides them (`storage-ha/chip.json` and `expected/fabric-certificates.json`), so this ticket is blocked by it. The matterjs-server fixture above serves for manual reproduction, but it must not be vendored.

## File ownership

At `matter-rs-server@ac9937e` with upstream `matter-rs@438b937`; the list is exhaustive (refreshed on 2026-11-10, see the triage refresh in Comments; extended on 2026-11-11 with the regions the Chief of Staff approved for Phase B, marked "Phase B", and with those that the review remediation granted, marked "Remediation").

- `crates/rs-matter-ws-controller/src/legacy.rs`, only:
  - the `rs_matter_controller::rs_matter::crypto` import (lines 24-27), only to drop `compute_key_identifier`, which nothing calls once the decoders stop deriving key identifiers;
  - Phase B: in `ChipConfigData::load` (lines 236-246), only the error mapping of its `from_json_bytes` call (line 245), so that a rejected certificate names the `chip.json` file;
  - Phase B: in `ChipConfigData::from_json_bytes` (lines 249-489), only the five `parse_matter_or_der_cert(&raw)?` calls (lines 326, 330, 334, 391, and 448), so that a rejected certificate names its `sdk-config` key;
  - the doc comment of `parse_matter_or_der_cert` (lines 1280-1283); its body (lines 1284-1313) stays as it is;
  - `decode_chip_spec_tlv_cert` (lines 1315-1494);
  - `decode_asn1_der_matter_cert`, `find_uncompressed_p256_pubkey_in_der`, and `parse_asn1_oid_value_u64` (lines 1496-1609), which a structured X.509 walk replaces, and its new private helpers, inserted after line 1609 and before the `Legacy Server File` section header (line 1611);
  - `LegacyMigrationReport` (lines 1808-1825): two new fields with their doc comments;
  - `LegacyDataInjector::inject_fabric_credentials` (lines 1884-2052): only its doc comment (lines 1884-1885), the RCAC (lines 1893-1903), the ICAC subject (lines 1927-1940), and a new block before them that reads the subjects of the certificates being migrated;
  - `LegacyDataLoader::migrate_if_needed` (lines 2823-2973): only a new block after the `inject_fabric_credentials` call (lines 2846-2848) and the two new fields in each of the report literals at lines 2905-2920 and 2949-2964;
  - In the tree after tickets 40 and 42 (Phase B), the regions before line 1612 keep their numbers, and the later ones moved: `LegacyMigrationReport` to lines 1817-1834, `inject_fabric_credentials` to lines 1893-2061 (RCAC at lines 1902-1912, ICAC subject at lines 1936-1949), `days_from_civil` to lines 2645-2657, and in `migrate_if_needed` (lines 2785-2937) the `inject_fabric_credentials` call to lines 2810-2812 and the report literals to lines 2869 and 2913.
  - Remediation: in the tree on 2026-11-11, the certificate regions, now the doc comment of `parse_matter_or_der_cert` (whose body stays as it is) through `legacy_subject_fabric_id` (lines 1280-1941), the `ChipConfigData::load` mapping (line 245), the five calls (lines 326, 330, 334, 391, and 448), the two `LegacyMigrationReport` fields (lines 2166-2174), the doc comment and subjects of `inject_fabric_credentials` (lines 2237-2241, 2248-2252, 2259, and 2292), and in `migrate_if_needed` the warning block (lines 3165-3181) and the report literals (lines 3253-3254 and 3299-3300).
  - read-only: `read_asn1_element` (lines 1240-1278), `days_from_civil` (lines 2681-2693), and every other region.
  - Other Wave 6 owners of this file, as their tickets name them on 2026-11-10: ticket 40 (`json_value_to_tlv_value` with its doc comment, lines 2565-2613, and its two calls at lines 2507 and 2534) and ticket 42 (a new `impl LegacyNodeData` block after line 1654, and in the `LegacyDataWriter` section, lines 2985-3274: a new `const fn` after line 2988, `LegacyWriteTask` at lines 2989-2998, the doc comments at lines 3008-3009, 3143, and 3148, a new `queue_interview` after `queue_removal` at lines 3105-3108, and the task loop of `write_tasks_to_disk` at lines 3215-3244 with a guard after it). No region overlaps.
- `crates/rs-matter-ws-controller/tests/legacy_migration_certificate_chain.rs` (new), including ticket 44's `crates/rs-matter-ws-controller/tests/support/mod.rs` read-only (`workspace_root`, `ScopedScratchDir`).
- `crates/matter-rs-server/tests/legacy_migration_certificate_chain_e2e.rs` (new), including `crates/matter-rs-server/tests/support/mod.rs` read-only.
- Phase B: in ticket 32's `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs` (A32 is finished), only the `PENDING` entries that this fix resolves and what names them: `CERTIFICATE_SUBJECT` with its doc comment (lines 88-91) and its two rows (lines 152-153), the word "(open)" of `CERTIFICATE_SERIAL_AND_VALIDITY` and `CERTIFICATE_KEY_IDENTIFIERS` (lines 94 and 99), and the last sentence of the doc comment of `python_matter_server_ha_storage_serves_what_python_matter_server_served` (lines 582-583).
- Remediation: in ticket 32's `crates/rs-matter-ws-controller/tests/compat_python_matter_server_chip_config.rs` and `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs`, their local fixture and certificate helpers and the imports only those used, replaced by the shared helpers below.
- Remediation: new helpers appended to `crates/matter-rs-server/tests/support/mod.rs` (lines 664-834 now, with their import at line 49) and to ticket 44's `crates/rs-matter-ws-controller/tests/support/mod.rs` (lines 110-231 now, with their imports at lines 37, 42, and 43 and the module doc sentence at lines 17-19 that said the module uses `std` only).
- Remediation: `fixtures/compat/python-matter-server-8.1.2/README.md`, which `SHA256SUMS` does not pin: its Pending Differences, Regenerating, and Consumers sections.
- This ticket.
- Read-only: ticket 32's `fixtures/compat/python-matter-server-8.1.2/` (except its `README.md`, Remediation) and `fixtures/compat/golden-storage/`, used through scratch copies under `target/`; no digest-pinned file under `fixtures/` changes.
- No manifest or `Cargo.lock`, nothing under `docs/`, no `CODING_STANDARDS.md`, `AGENTS.md`, or `GLOSSARY.md` (proposed doc text goes in Comments), and nothing in `/home/gp/Projects/matter-rs`.

## Acceptance criteria

- [ ] **Decoding.** From a scratch copy of ticket 32's `storage-ha/chip.json`, `ChipConfigData` decodes `f/<idx>/r`, `f/<idx>/i`, `f/<idx>/n`, `ExampleCARootCert1`, and `ExampleCAIntermediateCert1` with the subject and authority key identifiers, subjects, serials, and validity listed in ticket 32's `expected/fabric-certificates.json`, for both the TLV and the DER form.
- [ ] **No self-referencing AKID.** No decoded non-root certificate has an authority key identifier equal to its own subject key identifier.
- [ ] **Subjects.** The re-minted RCAC subject is `matter-rcac-id` 1 without a Fabric ID, the ICAC subject is `matter-icac-id` 2 without a Fabric ID, and the ICAC's issuer equals the RCAC's subject.
- [ ] **Visible gap.** A test asserts the warning and the two report fields while the migrated RCAC SKID differs from the python-matter-server SKI.
- [ ] **No regression.** `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `config_legacy_and_loaders`, and `compat_persisted_formats` pass, and nothing under `fixtures/` changes (`sha256sum -c` passes in every set). If a suite pins the old subject, report it in Comments before changing it.
- [ ] **Test first.** The new tests are written first and fail before the fix (paste the failures into Comments).
- [ ] **Upstream handoff.** Comments hold upstream issue text for the three upstream items, with the evidence above. No file in `/home/gp/Projects/matter-rs` changes.

## Verification

```sh
cargo test -p rs-matter-ws-controller --test legacy_migration_certificate_chain --test config_legacy_and_loaders --test compat_persisted_formats
cargo test -p matter-rs-server --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/legacy.rs crates/rs-matter-ws-controller/tests/legacy_migration_certificate_chain.rs
```

## Notes

- **Severity.** High, but latent until the Matter transport validates real certificate chains (research 04, section 5.3).
- **Validity is a triage decision, not part of this ticket.** Every python-matter-server certificate expires on 2030-12-30 (research 04, section 2.3). Re-minting with that validity would carry the same cutoff into the migrated Fabric; keeping upstream's default does not change what devices accept.
- **Not to confuse with startup certificate ingestion.** That path (`loaders.rs`) is separate; [ticket 18](18-fix-x509-skid-lookup-when-last-extension.md) fixed its SKID lookup.
- **Upstream is read-only** ([CODING_STANDARDS.md](../../../CODING_STANDARDS.md)): this ticket prepares the upstream issue text and changes nothing there.

## Comments

On 2026-11-10, A28 refreshed the triage (Wave 6, Phase A) at base `matter-rs-server@ac9937e` with upstream `matter-rs@438b937`. Only this file changed: File ownership is rewritten above; Status and Blocked by stay as they were.

**Method and upstream state.**
- Code read at `ac9937e` (`git show`; `legacy.rs` in the working tree was identical) and at `matter-rs@438b937`.
- Probe: a `git archive ac9937e` copy under `target/agent-28/`, a private clone of upstream detached at `438b9371650e` beside it, its own `CARGO_TARGET_DIR`, and a scratch test that is not committed. Input: the matterjs-server fixture `chip.json` (`matter-js/matterjs-server@0bd06f2`, SHA-256 `9fe21cbde13190db0753baa6f95dfd568c55b7532f8e98617b5022eb2a419db9`), cited, not committed. Independent values: Python `cryptography` 50.0.2 on the DER certificates, and a small Python TLV reader on `f/1/r|i|n`.
- Result: `cargo test -p rs-matter-ws-controller --test probe28_certificate_chain --locked --offline`: 4 passed (they print values and assert nothing), built against the private clone, clean and detached at `438b937`. The shared checkout printed `## main` and `438b937` at the start of the session. Later it printed `## main` and `3e41606`: `5bd53f8`, `29bf006`, and `3e41606` are docs only, with no change under `crates/rs-matter-controller/` or to any manifest. The probe files are deleted.
- CHIP SDK citations re-read at `project-chip/connectedhomeip@v1.4.2.0`: extension tags (`src/credentials/CHIPCert.h:81-86`), SHA-1 key identifiers (`src/credentials/GenerateChipX509Cert.cpp:88`, `:114`), issuer lookup by subject DN and key identifier (`src/credentials/CHIPCert.cpp:406`, `:437-445`), certificates without both key identifiers refused (`CHIPCert.cpp:141-144`), and `99991231235959Z` as Matter epoch 0 (`CHIPCert.cpp:1038-1062`).

**Findings.** Everything in What to build still holds; only line numbers moved.
- **TLV decoder.** `decode_chip_spec_tlv_cert` (lines 1315-1494) still reads extension tag 2 as the SKID and tag 3 as the AKID (lines 1402-1442) and then derives both (lines 1479-1480). Decoded `f/1/r`, `f/1/i`, and `f/1/n` give SKID = AKID = `6ddcbb3e...`, `3d01f3e4...`, and `5e552515...`. The certificates hold (tags 4 and 5, read with Python): `f4faa7dd...`/`f4faa7dd...`, `b9fb3cef...`/`f4faa7dd...`, and `c5be8fb7...`/`b9fb3cef...`. Subject, issuer, serial, validity (662774400 to 978134400), and signature come out right on this path.
- **Also in the TLV decoder (new).** It turns a not-after of 0, which means no well-defined expiration, into 1331152000 (lines 1360-1366), stretches a not-after that is not after the not-before (lines 1457-1459), and fills in values a certificate lacks: serial, validity, and signature defaults (lines 1323-1336), Fabric ID 1 for a NOC (line 1464), RCAC ID 1 (line 1474), and the issuer's RCAC ID from the subject (line 1484).
- **DER decoder.** `decode_asn1_der_matter_cert` (lines 1496-1575) scans for the public key and the Matter OIDs (lines 1506 and 1519-1539), derives the SKID (line 1561), sets AKID = SKID (line 1572), defaults serial and validity (lines 1564 and 1567-1568), and zeroes the signature (line 1573). `ExampleCARootCert1` and `ExampleCAIntermediateCert1` decode with SKID = AKID derived, validity 700000000 to 1331152000 instead of 662774400 to 978134400, and an all-zero signature.
- **Re-minted chain.** `inject_fabric_credentials` (lines 1884-2052): `CertValidity::default_operational()` at line 1891, `Cac::from_secret_key` at lines 1896-1903 with `Some(fabric_cfg.fabric_id)` at line 1898, the ICAC at lines 1927-1940 with the Fabric ID at line 1931, and the rotated NOC at lines 1997-2011. The probe matches the table above: RCAC subject `{rcac_id: 1, fabric_id: Some(2)}`, serial `0000000000000001`, validity 700000000 to 1331152000, SKID `6ddcbb3e...`; ICAC subject `{icac_id: 2, fabric_id: Some(2)}`, AKID `6ddcbb3e...`; NOC AKID `3d01f3e4...`.
- **No visible gap.** `LegacyMigrationReport` (lines 1808-1825) has no certificate field, and migration logs nothing about the difference. `find_x509_skid_extension` is still at `loaders.rs:776`.
- **Upstream at `438b937`.** `rs_matter.rs` and `authority.rs` did not change since `d7d3ae3` (that range touched only `btp.rs`, `clusters.rs`, `discovery.rs`, `ota.rs`, `subscription.rs`, and `virtual_net.rs`), so every upstream line cited in What to build holds, except that `CertBuilder::build` spans lines 1068-1116. Also relevant: `Cac::new_random` (line 1205), `Cac::from_secret_key` (lines 1216-1242, serial `rcac_id.to_be_bytes()` at line 1225), `Cac::from_tlv_bytes` (line 1358), and `SelfManagedAuthority::sign_noc_for_pubkey`, which signs every later NOC with `CertBuilder::build` (`authority.rs:582`, `:601`). Upstream's trackers still name the SHA-256 key identifier and the 4-byte magic only in `.scratch/matter-js-parity/research/03-facade-and-duplicated-primitives-inventory.md`, section 1, item 2.

**Fixable here now, and what upstream lacks at `438b937`.**
- Items 1 to 4 of What to build are fixable now. The probe re-minted the RCAC and ICAC without a Fabric ID: `SelfManagedAuthority::from_metadata` loads them, and a controller NOC that the authority issues afterwards passes `verify_signed_by` against that ICAC.
- Blocked upstream, with the API that is missing:
  1. **SHA-1 key identifiers.** `compute_key_identifier` (`rs_matter.rs:337-342`) is the only derivation, and `CertBuilder::build` calls it for both identifiers (lines 1097-1098) with no parameter to pass them.
  2. **Adopting an existing chain.** `Cac` offers only `new_random`, `from_secret_key` (which re-mints, with its own serial), and `from_tlv_bytes` (the sealed form), and every later NOC goes through `CertBuilder::build`. Probe: a chain built by hand with the SDK key identifiers loads through `from_metadata`, but the next controller NOC that the authority issues carries AKID `3d01f3e4...` against the ICAC SKID `b9fb3cef...`, and `verify_signed_by` fails with "certificate authority_key_id does not match issuer subject_key_id".
  3. **Signatures over the X.509 TBS.** `CertRef::verify_signed_by` (lines 965-978) checks the facade TBS (`encode_tbs_tlv`, line 670), `convert_x509_der_to_matter_tlv` (lines 982-1015) takes only `X509_MATTER_DER_MAGIC` (line 634, checked at line 992), and `from_metadata` (`authority.rs:488`) requires `cac.rcac_tlv() == meta.rcac_tlv` (line 499) and verifies the RCAC, ICAC, and NOC that way (lines 505-506, 529-530, 548-553). The facade TLV also has no place for an issuer Fabric ID. Probe: the SDK RCAC, as `ChipConfigData` converts it and installed through `Cac::from_tlv_bytes`, fails `from_metadata` with "ECDSA signature verification failed".

**Decision.**
1. **TLV decoder.** Read the SKID from extension tag 4 and the AKID from tag 5, and ignore tags 1 to 3 and 6. Keep a not-after of 0 as 0, as the DER form of the same certificate decodes. Take every field that `DecodedMatterCert` stores from the certificate. A certificate without serial, validity, subject ID, NOC Fabric ID, public key, SKID, AKID, or signature is rejected with `LegacyMigrationError::Certificate` naming the field, as the CHIP SDK refuses it (`CHIPCert.cpp:141-144`). An issuer ID that the issuer DN lacks stays `None`.
2. **DER decoder.** Walk the X.509 structure with `read_asn1_element`: serial (the INTEGER content bytes, as TLV tag 1 holds them), issuer and subject Matter attributes (16 hex digits; CATs 8), validity (UTCTime or GeneralizedTime as Matter epoch seconds, with `99991231235959Z` as 0 and a time before 2000 rejected), the P-256 key, the SKID (2.5.29.14), the AKID key identifier (2.5.29.35), and the signature converted from DER to raw `r || s`. The same rejection rule applies, and other DN attributes are ignored as the TLV decoder ignores them. This replaces the byte scans, so `find_uncompressed_p256_pubkey_in_der` and `parse_asn1_oid_value_u64` go.
3. **Re-minted subjects.** The RCAC and ICAC keep the subject of the certificate they replace: its RCAC or ICAC ID, and its Fabric ID, which is `None` for every python-matter-server certificate. That is the ticket's `None` for python-matter-server data, and no change for facade-format `chip.json` files such as the golden storage set (`Some(1)`). Then the RCAC subject, ICAC subject and issuer, and NOC subject and issuer DNs equal the SDK's. Chain building matches DN and key identifier (SDK `CHIPCert.cpp:406`, `:437-445`), so the DN is the half of that match that this repository controls.
4. **Serial and validity stay as upstream mints them**, the triage decision the Notes ask for. `Cac::from_secret_key` takes no serial, chain building matches neither, and copying the validity would end the migrated Fabric on 2030-12-30.
5. **Visible gap.** `LegacyMigrationReport` gains `legacy_rcac_subject_key_id: Option<[u8; 20]>` (the SKID of the RCAC in `f/<idx>/r`) and `migrated_rcac_subject_key_id: Option<[u8; 20]>`, both set by a `chip.json` migration and `None` otherwise. When they differ, `migrate_if_needed` logs one warning (target `rs_matter_ws_controller::legacy`) with the Fabric ID, the compressed Fabric ID, and both identifiers in lowercase hex. The warning says that Commissioned Nodes commissioned by python-matter-server cannot validate this Controller's NOC chain until `rs-matter-controller` issues CHIP SDK key identifiers and X.509 signatures. `MatterServer::legacy_migration_report()` already exposes the report.
6. No ADR-0003 rule changes, but its Guardrail 3, steps 2 and 3, should say what migration keeps and what it re-mints, in an amendment (see Proposed doc text below).

**Rejected alternatives.**
- **Keep the python-matter-server RCAC and ICAC verbatim**, as research 04 proposed and matterjs-server does: `from_metadata` rejects the SDK signature (upstream item 3).
- **Re-mint with the SDK key identifiers** in certificates built by hand: every NOC that upstream issues afterwards fails `verify_signed_by` (upstream items 1 and 2), and the hand-built sealed `Cac` would copy upstream's private layout.
- **Copy the SDK serial and validity**: see decision 4.
- **Always `None` for the Fabric ID**: same result for python-matter-server data, but it changes the re-minted RCAC for facade-format files with no gain.
- **Keep the tolerant fallbacks** (derived identifiers, default validity, serial, and IDs): a fabricated identifier misreports what devices hold, and python-matter-server could never have run a Fabric with such a certificate.
- **Reuse `find_x509_skid_extension`** (`loaders.rs:776`): it returns only the SKID and reports `StartupLoaderError` with a file name. A shared X.509 module for both loaders would be a later refactor of `loaders.rs` and `lib.rs`, outside this ticket.
- **Compute SHA-1 identifiers here**: no SHA-1 crate is a dependency (rule 8), and the result hits upstream items 1 and 2 anyway.

**Test plan.** Every expected value comes from ticket 32's committed files or from literals. Each test fails before the change.
- `crates/rs-matter-ws-controller/tests/legacy_migration_certificate_chain.rs` (new), on scratch copies of `chip.json`:
  - `chip_config_decodes_sdk_tlv_certificates_with_their_own_key_identifiers`: `f/<idx>/r`, `f/<idx>/i`, and `f/<idx>/n` of `storage-ha` and of both Fabrics of `storage-multi-fabric` decode with the expected public key, SKID, AKID, subject, issuer IDs, serial, and validity. No non-root certificate has AKID = its own SKID, and each AKID is its issuer's SKID. Fails before: derived identifiers.
  - `chip_config_decodes_sdk_der_ca_certificates_with_their_own_fields_and_signature`: `ExampleCARootCert1` and `ExampleCAIntermediateCert1` decode with the same fields, and their signatures verify with `verify_p256` over the TBS bytes cut from the DER, using the RCAC key from `expected/`. Signatures are verified, never pinned (ADR-0005). Fails before: derived identifiers, default validity, zero signature.
  - `chip_config_rejects_certificates_without_key_identifiers`: in-memory copies with the SKID or AKID removed (TLV context tag 4 or 5 turned into 6, the future extension; the DER SKID or AKID OID changed to one the decoder ignores) fail with `LegacyMigrationError::Certificate`. Fails before: accepted with derived identifiers.
  - `chip_config_decodes_no_well_defined_expiration_as_zero_in_both_forms`: `f/1/r` with its not-after bytes zeroed, and `ExampleCARootCert1` with its not-after replaced by GeneralizedTime `99991231235959Z` (three lengths adjusted), both decode a not-after of 0. Fails before: 1331152000.
- `crates/matter-rs-server/tests/legacy_migration_certificate_chain_e2e.rs` (new), on `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, with `support` read-only (`ScopedScratchDir`, `copy_dir_recursive`, `snapshot_tree`, `local_options_with`, `LocalMatterServer`, `EventCapture`, `add_commissionable_device`):
  - `python_matter_server_migration_keeps_subject_names_and_reports_the_key_identifier_gap`: migrate a scratch copy of `storage-ha` with `--vendorid 4939 --fabricid 2` and commission a new virtual device. The RCAC and ICAC that the device holds have subjects `{rcac_id: 1, fabric_id: None}` and `{icac_id: 2, fabric_id: None}`, the ICAC issuer is RCAC 1 and no ICAC, and both public keys are the expected SDK keys. The report holds the expected SDK RCAC SKI and a different migrated SKID, the one the device's RCAC carries. Exactly one migration warning carries both in hex. `fixtures/` stays byte-identical. Written in two steps: the subject assertions first, which fail at run time (`fabric_id: Some(2)`), then the report and warning assertions, which fail to compile until the fields exist.
  - `golden_storage_migration_reports_equal_rcac_key_identifiers_without_warning`: the facade-format golden storage reports equal identifiers and logs no such warning. Fails before: the fields do not exist.
- No regression: `config_legacy_and_loaders`, `compat_persisted_formats`, and ticket 32's `compat_python_matter_server_chip_config`. `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `legacy_migration_fidelity_e2e`, ticket 32's `compat_python_matter_server_storage_e2e`, and `e2e_matter_server` filtered to `e2e_legacy_python_migration_writer_sync_and_startup_directory_ingestion`. `sha256sum -c` in both sets. Clippy `-D warnings` for `-p rs-matter-ws-controller --all-targets` and `-p matter-rs-server --tests`. `rustfmt --edition 2024 --check` on the three files. Upstream state is recorded with every result.
- I found no suite that pins the old subject: the golden e2e checks only the public keys, and `config_legacy_and_loaders` and `e2e_matter_server` use facade certificates with `Some(1)`, which decision 3 keeps.

**What ticket 32's set must hold for this ticket** (the Chief of Staff can check it when A32 finishes):
- `storage-ha/chip.json` (vendor 4939, Fabric 2, CA index 1), written by the pinned SDK, with `ExampleOpCredsCAKey1` and `ExampleOpCredsICAKey1` (raw 97 bytes), `ExampleCARootCert1` and `ExampleCAIntermediateCert1` (X.509 DER), `f/1/r`, `f/1/i`, and `f/1/n` (Matter TLV), `f/1/m`, `f/1/k/0`, `g/fidx`, and `repl-config.caList`.
- Next to it, the node file that lets a Matter Server started with `--vendorid 4939 --fabricid 2` migrate it; ticket 32's own e2e proves that.
- `storage-multi-fabric/chip.json`, with `f/1/*` and `f/2/*` under one RCAC and ICAC.
- `expected/fabric-certificates.json`, for each storage and Fabric index, for the RCAC, the ICAC, and the controller NOC, and for each form that `chip.json` holds (TLV `f/<idx>/r|i|n`; DER `ExampleCARootCert1` and `ExampleCAIntermediateCert1`), naming the `chip.json` key, with:
  - the public key (65-byte uncompressed point, lowercase hex);
  - the SKID and the AKID (20 bytes, lowercase hex);
  - the subject and issuer DN as Matter attributes (`matter-rcac-id`, `matter-icac-id`, `matter-node-id`, `matter-fabric-id`, `matter-noc-cat`), as integers or 16-hex-digit strings;
  - the serial (lowercase hex of the DER INTEGER content bytes, the bytes of TLV tag 1);
  - not-before and not-after, as Matter epoch seconds or RFC 3339 UTC, consistently.
- Those values are derived by Python `cryptography` (DER) and the SDK `TLVReader` with the `CHIPCert.h` tags (TLV), never by this repository's Rust code. No signature bytes are needed.
- `expected/pending.json`: see question 1.

**Upstream items** (for the Chief of Staff to record on the wiki; the issue text comes with the closing comment): the three items above, each with its evidence: the identifier table of What to build, probe 4 (SDK identifiers break the next NOC), and probe 3 (the SDK RCAC fails `from_metadata`).

**Proposed doc text, later** (in the closing comment, for the docs pass):
- a dated amendment to ADR-0003, after the 2026-11-10 node attribute amendment, refining Guardrail 3, steps 2 and 3: what migration keeps and re-mints, the rejection rule, the warning and the report fields, and the upstream items;
- a bullet in "Behavior Changes" of `docs/deployment.md`.

**Questions for the Chief of Staff.**
1. Does any ticket 32 test assert the migrated certificate fields that `expected/pending.json` lists under ticket 28? If one does, decision 3 makes the subject entries match, so the ratchet fails. Either keep those entries informational, or plan a fixture-only edit of `expected/pending.json` and `SHA256SUMS`, and name its owner.
2. Do you approve rejecting, and so failing migration, for a Legacy Data Store certificate without a required field, instead of fabricating the field (decisions 1 and 2)?
3. Do you approve two report fields instead of the one that the old ownership named?
4. My module suite needs ticket 44's `support` harness, because ticket 44's guardrail flags `CARGO_MANIFEST_DIR` in a suite. May Phase B start only after ticket 44 lands?

On 2026-11-10, the Chief of Staff approved A28's refreshed plan, with Phase B to start once [ticket 32](32-real-format-python-matter-server-fixture-set.md)'s set exists and [ticket 44](44-shared-test-harness-for-rs-matter-ws-controller-suites.md) is closed. Rejecting a certificate that lacks a required field is approved, as a migration failure before anything is written that names the file, the certificate, and the field. A not-after of 0 is not a missing field: the Matter certificate format uses it for no well-defined expiration, which maps to the X.509 time `99991231235959Z`, so it is neither rejected nor read as 2042 (cite the specification section or the CHIP SDK code in the closing comment). The two report fields are approved. The three upstream items (truncated SHA-256 key identifiers instead of SHA-1, no way to pass key identifiers or reuse an existing chain, and signatures that do not cover the X.509 TBS) go to the wiki's Upstream Coordination page at the wave's ingest, and the question about ticket 32's pending expectations goes to A32.

On 2026-11-11, A28 implemented this ticket (Wave 6, Phase B) in the shared working tree at base `matter-rs-server@ac9937e`, after tickets 32 and 44 closed, on the plan the Chief of Staff approved on 2026-11-10. Status: `closed`.

**Files changed** (all within File ownership, including the Phase B regions):
- `crates/rs-matter-ws-controller/src/legacy.rs`:
  - `decode_chip_spec_tlv_cert` rewritten;
  - `decode_asn1_der_matter_cert` rewritten as a structured X.509 walk, replacing `find_uncompressed_p256_pubkey_in_der` and `parse_asn1_oid_value_u64`;
  - new private helpers next to them (`MatterDnIds`, `missing_certificate_field`, `with_certificate_context`, `tlv_tagged_elements`, `matter_dn_from_tlv`, `tlv_certificate_time`, `p256_public_key`, `key_identifier`, `der_element`, `bit_string_bytes`, `x509_matter_dn`, `x509_time_to_matter_epoch`, `ecdsa_signature_to_raw`, `rcac_subject_key_id`, and `migrated_subject_fabric_id`);
  - the doc comment of `parse_matter_or_der_cert`;
  - the error mapping in `ChipConfigData::load` and at the five `parse_matter_or_der_cert` calls of `from_json_bytes`;
  - two fields of `LegacyMigrationReport`;
  - the RCAC and ICAC subjects and the doc comment of `inject_fabric_credentials`;
  - in `migrate_if_needed`, the warning block and the two report literals;
  - `compute_key_identifier` dropped from the imports.
- `crates/rs-matter-ws-controller/tests/legacy_migration_certificate_chain.rs` (new, 4 tests), including ticket 44's `support` read-only.
- `crates/matter-rs-server/tests/legacy_migration_certificate_chain_e2e.rs` (new, 2 tests), including `support` read-only.
- `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs`, only:
  - `CERTIFICATE_SUBJECT` and its two `PENDING` rows, deleted;
  - "(open)" changed to "(closed)" in `CERTIFICATE_SERIAL_AND_VALIDITY` and `CERTIFICATE_KEY_IDENTIFIERS`;
  - the last sentence of the doc comment of `python_matter_server_ha_storage_serves_what_python_matter_server_served`.
- This ticket. No manifest, `Cargo.lock`, fixture, ADR, or guide changed, and nothing in `/home/gp/Projects/matter-rs`.

**What changed** (decisions 1 to 5 of the triage refresh):
- **Decoding.** `ChipConfigData` decodes every certificate of `chip.json` with the fields it holds:
  - serial;
  - issuer and subject Matter attributes;
  - validity, with a not-after of 0 or X.509 `99991231235959Z` kept as 0 (no well-defined expiration; CHIP SDK `src/credentials/CHIPCert.cpp:1038-1062` at `v1.4.2.0`);
  - P-256 public key;
  - subject and authority key identifiers (TLV extension tags 4 and 5, X.509 2.5.29.14 and 2.5.29.35);
  - signature (raw `r || s`).
- **Rejection.** A certificate without one of these fails `ChipConfigData::load`, and so migration, before migration writes anything. The `LegacyMigrationError::Certificate` names the field, and the error names the `chip.json` path and the `sdk-config` key, for example: ``<storage>/chip.json: `f/1/i`: Matter TLV certificate has no subject key identifier (extension tag 4)``.
- **Subjects.** The re-minted RCAC and ICAC keep the subject Fabric ID of the certificate each replaces: `None` for python-matter-server, and `Some(1)` as before for the facade-format golden storage set. Their serial, validity, key identifiers, and signatures stay as `rs-matter-controller` mints them.
- **Report.** `LegacyMigrationReport` has `legacy_rcac_subject_key_id` and `migrated_rcac_subject_key_id`, both `Option<[u8; 20]>`. While they differ, migration logs one warning (target `rs_matter_ws_controller::legacy`) with `fabric_id`, `compressed_fabric_id`, and both identifiers in lowercase hex.

**Tests, written first; failures before the fix.** Upstream for these runs printed `## main` and `6408f20`. The working tree is ticket 32's set and ticket 44's harness on top of `ac9937e`.
- `cargo test -p rs-matter-ws-controller --test legacy_migration_certificate_chain`: 0 passed, 4 failed.
  - `sdk_tlv_certificates_decode_with_their_own_fields`: for example ``storage-ha `f/1/r` `subject_key_identifier`: decoded "96441f614b7427873dd1bd5fccb6092f7092385d", expected "24ee40df9010844e61d8b5e6fb74f17c8baffcb1"`` and ``storage-ha `f/1/i`: names its own key as its authority``, for every Fabric of both storages.
  - `sdk_der_ca_certificates_decode_with_their_own_fields_and_signature`: derived identifiers; ``not_after_matter_epoch_s`: decoded 1331152000, expected 978134400``; "the decoded signature does not verify over the TBS bytes"; and ``signature 0000...0000 differs from the TLV form's 3f433304...``.
  - `certificate_without_a_key_identifier_is_rejected_before_migration_writes`: "`f/1/i` without its subject key identifier: loaded without an error".
  - `no_well_defined_expiration_decodes_as_not_after_zero_in_both_forms`: "assertion `left == right` failed: TLV `f/1/r` not-after" (the old decoder substituted 1331152000).
- `cargo test -p matter-rs-server --test legacy_migration_certificate_chain_e2e`: did not compile, with four ``error[E0609]: no field `legacy_rcac_subject_key_id` on type `LegacyMigrationReport` `` errors (two of them for `migrated_rcac_subject_key_id`).
- Decision 3 is tested by ticket 32's ratchet, which passed before the fix (5 passed). After the fix, before I deleted the two rows, it failed: `storage-ha Certificate { certificate: "rcac", field: "subject" } now matches [["matter-rcac-id","0000000000000001"]]; remove its PENDING entry`, and the same for the ICAC.

**Results after the fix.** Upstream printed `## main` and `e65bd8d` before and after each run. That is docs only after `6408f20`, which changes `crates/rs-matter-controller/src/` outside `rs_matter.rs`, `authority.rs`, and `store.rs`; those three files are byte-identical to `438b937`. So these results are informational, and the pinned gate at `438b937` decides. `MATTER_RS_UPSTREAM_COMMIT` was not set.
- `rs-matter-ws-controller`: `legacy_migration_certificate_chain` 4 passed, `config_legacy_and_loaders` 7 passed, `compat_persisted_formats` 7 passed, and `compat_python_matter_server_chip_config` 3 passed.
- `matter-rs-server`:
  - `legacy_migration_certificate_chain_e2e`: 2 passed;
  - `compat_python_matter_server_storage_e2e`: 5 passed;
  - `compat_golden_storage_e2e`: 2 passed, 1 ignored;
  - `legacy_octet_string_migration_e2e`: 2 passed;
  - `legacy_migration_fidelity_e2e`: 9 passed;
  - `legacy_float_migration_e2e`: 4 passed;
  - `migrated_node_attributes_e2e`: 2 passed;
  - `e2e_matter_server` filtered to `e2e_legacy_python_migration_writer_sync_and_startup_directory_ingestion`: 1 passed.
- `rs-matter-ws-client`: `repo_guardrails` 52 passed, 1 ignored, also when rerun after this comment was written (zero dashes and Markdown links included); `dependency_guardrails` 30 passed.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean on stable 1.99.1. The first run flagged `clippy::chunks_exact_to_as_chunks` in `ecdsa_signature_to_raw`, which now uses `as_chunks_mut`, stable since 1.88.
- `CARGO_TARGET_DIR=target/agent-28/msrv cargo +1.92 check -p rs-matter-ws-controller -p matter-rs-server --all-targets --locked`: clean.
- `rustfmt --edition 2024 --check` on the four Rust files: clean. Before formatting `legacy.rs`, `--check` showed hunks only in my regions.
- `sha256sum -c SHA256SUMS` in `fixtures/compat/python-matter-server-8.1.2` and `fixtures/compat/golden-storage`: OK. `git status` shows no change of mine under `fixtures/`, in any `Cargo.toml`, or in `Cargo.lock`.

**Deviations, and why.**
- **Ownership.** It grew by the regions the Chief of Staff approved on 2026-11-11: the error mapping in `ChipConfigData::load`, the five calls in `from_json_bytes`, and the `PENDING` entries of ticket 32's e2e suite with the two "(open)" words and the doc comment sentence that named them. File ownership above lists them with line numbers.
- **Test plan.** The subject assertions through a newly commissioned device were not repeated in my e2e suite: ticket 32's HA test already compares the RCAC and ICAC that such a device receives, and after the two rows went, its ratchet requires the subjects to match. My e2e suite covers what no other test does, the report fields and the warning, plus the golden storage case without a warning.
  - The planned test names changed:
    - `sdk_tlv_certificates_decode_with_their_own_fields`;
    - `sdk_der_ca_certificates_decode_with_their_own_fields_and_signature`;
    - `certificate_without_a_key_identifier_is_rejected_before_migration_writes`;
    - `no_well_defined_expiration_decodes_as_not_after_zero_in_both_forms`;
    - `python_matter_server_rcac_key_identifier_gap_is_reported_and_warned_once`;
    - `golden_storage_rcac_key_identifier_is_reported_unchanged_without_a_warning`.
  - The rejection test compares the Fabric label and the next Node ID before and after the failed migration, because the default label is `DEFAULT_FABRIC_LABEL` (`"Home"`), not `"HomeAssistant"` as my first draft assumed.
- **Strictness beyond missing fields.** A field of the wrong shape is rejected the same way as a missing one: a key identifier other than 20 bytes, a public key that is not a P-256 point, a time that is not a valid UTC time or lies outside 32-bit Matter epoch seconds, and a signature that is not a P-256 `ECDSA-Sig-Value`. The CHIP SDK refuses such certificates too. TLV decode errors of a certificate also get the file and key context.
- **Hex case.** The X.509 Matter attributes accept upper- and lowercase hex, where the SDK requires uppercase (`src/credentials/CHIPCert.cpp:963-990`). This tolerance costs nothing.
- **No pinned run** (brief): every result above is from the live tree.

**Upstream issue text** (for an upstream session to file; the Chief of Staff records the items on the Upstream Coordination wiki page at ingest). The lines below are at `matter-rs@438b937`, and `rs_matter.rs` and `authority.rs` are unchanged at `e65bd8d`.
1. **Key identifiers are truncated SHA-256, not SHA-1.**
   - The code: `rs_matter::crypto::compute_key_identifier` (`crates/rs-matter-controller/src/rs_matter.rs:337-342`) takes the first 20 bytes of the SHA-256 of the public key. The Matter certificate profile and the CHIP SDK use the SHA-1 of the 65-byte uncompressed key, method 1 of RFC 5280 Section 4.2.1.2 (CHIP SDK `src/credentials/GenerateChipX509Cert.cpp:88` and `:114` at `v1.4.2.0`).
   - Effect: every certificate that `CertBuilder::build` issues carries key identifiers that no CHIP SDK chain matches. For the RCAC key of `fixtures/compat/python-matter-server-8.1.2/storage-ha` (in `matter-rs-server`), the SDK's SKI is `24ee40df9010844e61d8b5e6fb74f17c8baffcb1` and the facade's is `96441f614b7427873dd1bd5fccb6092f7092385d`.
   - Why it matters: CHIP chain validation finds a certificate's issuer by subject DN and by key identifier equal to the certificate's AKID (`src/credentials/CHIPCert.cpp:404-445`). So a device that python-matter-server commissioned cannot chain a NOC issued under the facade's identifiers to its RCAC.
   - Request: derive key identifiers with SHA-1 as the specification does, or accept them as parameters (item 2).
2. **No explicit key identifiers, and no way to adopt an existing chain.**
   - `CertBuilder::build` (`rs_matter.rs:1068-1116`) derives both key identifiers itself (lines 1097-1098).
   - `Cac` comes only from `new_random` (line 1205), from `from_secret_key` (lines 1216-1242), which re-mints the RCAC with the serial `rcac_id.to_be_bytes()` (line 1225), or from its sealed form, `from_tlv_bytes` (line 1358).
   - `SelfManagedAuthority` signs every later NOC through `CertBuilder::build` (`authority.rs:582`, `:601`).
   - So a Fabric can neither keep an existing RCAC and ICAC nor issue NOCs whose AKID is that ICAC's SKI.
   - Evidence: on 2026-11-10 a probe at `438b937` built a facade chain by hand with the CHIP SDK key identifiers of the matterjs-server fixture `chip.json`. `SelfManagedAuthority::from_metadata` loaded it, but the next controller NOC that the authority issued carried AKID `3d01f3e432030a69dd0f8a09f39f37fa3312c952`, the facade identifier of the ICAC key, against the ICAC's SKI `b9fb3ceff193c69c8f660b7c07f6fab5d099f096`. `CertRef::verify_signed_by` then failed with "certificate authority_key_id does not match issuer subject_key_id".
   - Request: an authority constructor that adopts an existing RCAC and ICAC with their keys, and issuance that takes the AKID from the issuer certificate's SKI.
3. **Certificates are neither Matter TLV nor X.509, and signatures cover the facade's own TBS.**
   - Encoding: `DecodedMatterCert::encode_tbs_tlv` (`rs_matter.rs:670`) and the facade TLV use their own tags (6 subject kind, 7 ID, 8 Fabric ID, 10 SKI, 14 AKI) where the Matter certificate TLV has tag 6 for the subject DN and tag 10 for the extensions (CHIP SDK `src/credentials/CHIPCert.h:68-86`). The facade TLV can also hold neither an issuer Fabric ID nor other DN attributes.
   - Verification: `CertRef::verify_signed_by` (lines 965-978) verifies over that TBS, and `convert_x509_der_to_matter_tlv` (lines 982-1015) accepts only the facade's `X509_MATTER_DER_MAGIC` wrapper (line 634, checked at line 992).
   - Loading: `SelfManagedAuthority::from_metadata` (`authority.rs:488`) requires `cac.rcac_tlv() == meta.rcac_tlv` (line 499) and verifies the RCAC, ICAC, and NOC that way (lines 505-506, 529-530, and 548-553).
   - So no certificate that the CHIP SDK issued can become a Fabric's chain, and no device can verify a certificate that the facade signs.
   - Evidence: the SDK RCAC, as this repository decodes it and installed through `Cac::from_tlv_bytes`, fails `from_metadata` with "ECDSA signature verification failed" (probe at `438b937`, 2026-11-10).
   - Request: the Matter certificate TLV and X.509 DER encodings with signatures over the X.509 TBS, as `rs-matter`'s certificate module provides them (upstream's `.scratch/matter-js-parity/research/03-facade-and-duplicated-primitives-inventory.md`, sections 1 and 2).

**Proposed doc text** (for the docs pass; I edited no ADR or guide):
- `docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md`, a new amendment at the end:
  > ## Amendment (2026-11-11): Migration Reads the Legacy Data Store's Certificates as They Are, Keeps Their Subjects, and Reports the Key Identifier Gap
  >
  > On 2026-11-11 we made first-start migration read the certificates of the Legacy Data Store as they are and keep their subjects in the RCAC and ICAC it re-mints (ticket 28, `.scratch/matter-rs-server/issues/28-migration-re-mints-rcac-icac-with-different-key-identifiers.md`, on the evidence of research 04, finding F2, and of ticket 32's python-matter-server 8.1.2 fixture set), refining steps 2 and 3 of Architectural Guardrail 3. Until then the Matter TLV decoder read extension tags 2 and 3 as the key identifiers, which are key usage and extended key usage, and derived both identifiers from the certificate's own key, and the X.509 decoder derived them, defaulted serial and validity, and zeroed the signature. The re-minted RCAC and ICAC carried the Fabric ID in their subjects. Everything else in this ADR stands.
  >
  > - **Decision**:
  >   - `ChipConfigData` decodes the Matter TLV certificates (`f/<idx>/r`, `f/<idx>/i`, `f/<idx>/n`) and the X.509 DER CA certificates (`ExampleCARootCert<N>`, `ExampleCAIntermediateCert<N>`) with the fields they hold: serial, issuer and subject Matter attributes, validity, public key, subject and authority key identifiers (TLV extension tags 4 and 5; X.509 extensions 2.5.29.14 and 2.5.29.35), and signature (raw `r || s`). A not-after of 0, X.509 `99991231235959Z`, is 0, no well-defined expiration.
  >   - A certificate that lacks one of these fields, or holds one of the wrong shape, fails migration before anything is written, with a `LegacyMigrationError::Certificate` that names the `chip.json` file, the `sdk-config` key, and the field. Nothing is derived or defaulted.
  >   - `LegacyDataInjector::inject_fabric_credentials` still re-mints the RCAC and ICAC with the Legacy Data Store's CA keys, now with the subject of the certificate each replaces, which for python-matter-server carries no Fabric ID. So the subject and issuer DNs of the RCAC, ICAC, and controller NOC are the ones that Commissioned Nodes hold. Their key identifiers, serials, validity (`rs-matter-controller`'s default, 2022-03-07 to 2042-03-07), and signatures are what `rs-matter-controller` mints.
  >   - `LegacyMigrationReport` records `legacy_rcac_subject_key_id` and `migrated_rcac_subject_key_id`. While they differ, migration logs one warning with the Fabric ID, the compressed Fabric ID, and both identifiers.
  > - **Rationale**:
  >   - A CHIP device finds a certificate's issuer by subject DN and key identifier (CHIP SDK `src/credentials/CHIPCert.cpp:404-445` at `v1.4.2.0`). The DN is the half of that match that this repository controls. Matching key identifiers and signatures need `rs-matter-controller` to issue SHA-1 key identifiers, take explicit ones or adopt an existing chain, and sign the X.509 form (the three upstream items of ticket 28).
  >   - Keeping the python-matter-server RCAC and ICAC verbatim, as matterjs-server does, fails `SelfManagedAuthority::from_metadata`, which verifies signatures over its own TBS. Re-minting with the CHIP SDK key identifiers loads, but every NOC that `rs-matter-controller` issues afterwards fails `CertRef::verify_signed_by`.
  >   - Serial and validity play no part in chain building. Copying the CHIP SDK's validity would end the migrated Fabric on 2030-12-30.
  >   - The CHIP SDK refuses a certificate without both key identifiers (`src/credentials/CHIPCert.cpp:141-144`), so python-matter-server never ran a Fabric with one, and an identifier made up for it would misreport what devices hold.
  > - **Enforcement**:
  >   - `crates/rs-matter-ws-controller/tests/legacy_migration_certificate_chain.rs` decodes both `chip.json` files of `fixtures/compat/python-matter-server-8.1.2/` against `expected/fabric-certificates.json`. It checks the TLV forms of every RCAC, ICAC, and NOC, and the DER CA certificates, whose signatures verify over their own TBS bytes. It also rejects certificates without a key identifier before migration writes, and decodes a not-after of 0 as 0 in both forms.
  >   - `crates/matter-rs-server/tests/legacy_migration_certificate_chain_e2e.rs` pins the report fields and the one warning for `storage-ha`, and equal fields without a warning for the golden storage set.
  >   - `PENDING` in `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs` no longer lists the RCAC and ICAC subjects; it still lists their serial, validity, and key identifiers.
  > - **Consequences**:
  >   - Devices that python-matter-server commissioned still cannot validate the migrated Controller's NOC chain until `rs-matter-controller` changes. This is latent while the `VirtualFabricNetwork` does not validate chains as a device does, and the warning makes it visible on every migrated installation.
  >   - Stores migrated before this amendment keep an RCAC and ICAC with the Fabric ID in their subjects, and devices commissioned since then hold that RCAC.
  >   - A `chip.json` with a certificate that the CHIP SDK itself would refuse now fails startup instead of migrating with made-up identifiers.
- `docs/deployment.md`, a bullet in a "Behavior Changes on 2026-11-11" section:
  > - **Migrated Fabric certificates keep python-matter-server's subject names, and the key identifier gap is reported** (ticket 28): migration reads the certificates in `chip.json` as they are. When one lacks a field such as a key identifier, startup fails with an error that names the file, the certificate, and the field, instead of migrating with an identifier made up for it. The RCAC and ICAC that migration re-mints keep the python-matter-server subject names, without a Fabric ID. Their key identifiers, serials, validity, and signatures are still `rs-matter-controller`'s, so devices that python-matter-server commissioned cannot yet validate this Matter Server's certificate chain. Migration logs a warning that names both RCAC key identifiers, and `LegacyMigrationReport` records them (ADR-0003, 2026-11-11 certificate amendment).

**Open questions.**
1. The ADR-0003 amendment and the deployment note above, for the docs pass.
2. Follow-up candidate: `legacy.rs` now walks the whole X.509 TBS, while `loaders.rs` keeps its own partial walk (`find_x509_skid_extension` and `extract_printable_subject_from_tbs`). One shared DER module would serve both; that refactor touches `loaders.rs` and `lib.rs`, outside this ticket.
3. Once upstream issues CHIP SDK key identifiers:
   - `legacy_migration_certificate_chain_e2e` fails by design, because it pins the migrated SKID `96441f61...`, and its warning test should then assert that no warning is logged;
   - ticket 32's `PENDING` key identifier rows start to match and must be deleted.

On 2026-11-11, A28 remediated the Chief of Staff's review of this ticket (Wave 6) in the same session, in the shared working tree at base `matter-rs-server@ac9937e`, within the ownership that the review granted (File ownership above, marked "Remediation"). Status stays `closed`.

**Item 1: one copy of each fixture helper per crate.**
- `crates/matter-rs-server/tests/support/mod.rs`: one import (`DecodedMatterCert`, `MatterCertSubject`; line 49) and a section appended at the end, "The python-matter-server 8.1.2 fixture set (ticket 32)" (lines 664-834): `python_matter_server_set_dir`, `read_python_matter_server_expected` (named apart from `read_expected`, which reads the golden storage set), `prepare_python_matter_server_storage`, `commission_new_device`, `sorted_dn`, `sorted_expected_dn`, `certificate_fields`, and `expected_certificate_field`. 173 lines added; none changed or removed.
- `crates/rs-matter-ws-controller/tests/support/mod.rs`: the imports these need (lines 37, 42, and 43) and the same section without the two server helpers (lines 110-231). Its helpers use `unwrap_or_else` with `panic!`, because this module does not allow `clippy::expect_used`.
- `certificate_fields` is now the only copy of `decoded_fields` and `migrated_certificate_fields`. It keeps `matter-noc-cat` (8 hex digits), which the e2e copy dropped. `expected_certificate_field` sorts an expected DN as `certificate_fields` sorts a decoded one.
- The four suites define none of these any more. The four `set_dir` copies are gone, as are the three expected-file readers (among them the storage e2e copy that shadowed `support::read_expected`), the copies of `sorted_dn`, `sorted_expected_dn`, `decoded_fields`, and `migrated_certificate_fields`, and the imports that only they used.
- `prepare_storage` (now `prepare_python_matter_server_storage`) and `commission_new_device` moved from ticket 32's storage e2e suite into `support`, unchanged in behavior, because my e2e suite needs them too.

**Item 2: `crates/rs-matter-ws-controller/src/legacy.rs`.**
- `DerReader` (lines 1549-1613), a cursor over the DER elements of one value, with `new`, `is_done`, `peek_tag`, `next_any`, `next(tag, what)`, `enter(tag, what)`, and `finish(what)`.
  - It replaces the 25 `der_element` calls and their 15 `*_pos` cursors in `decode_asn1_der_matter_cert`, `x509_matter_dn`, `x509_time_to_matter_epoch`, and `ecdsa_signature_to_raw`; `der_element` is gone.
  - Its errors read "X.509 certificate is not valid DER: ...", "X.509 certificate has no `<what>`", "X.509 certificate `<what>` has DER tag 0x.., expected 0x..", and "X.509 certificate `<what>` has bytes after its last element".
- `CertificateForm` (lines 1326-1342), `MatterTlv` or `X509`, whose `Display` writes "Matter TLV" or "X.509".
  - Every certificate error comes from `certificate_error(form, detail)`, which reads "`<form>` certificate `<detail>`", or from `missing_certificate_field(form, field)`, which reads "`<form>` certificate has no `<field>`".
  - The `FORM` strings are gone.
- `legacy_subject_fabric_id` (lines 1926-1941) is the renamed `migrated_subject_fabric_id`, called at lines 2248 and 2250 of `inject_fabric_credentials`.
- `parse_chip_json_cert(key, raw)` (lines 1320-1324) holds the one `map_err` with `with_certificate_context`. The five calls of `from_json_bytes` (lines 326, 330, 334, 391, and 448) read `parse_chip_json_cert(key, &raw)?`.
- The messages keep their wording, so a rejection still reads, for example, ``<storage>/chip.json: `f/1/i`: Matter TLV certificate has no subject key identifier (extension tag 4)``.

**Item 3: the set's `README.md`.** `SHA256SUMS` does not pin it: the file has 15 entries, none of them the README, and `sha256sum -c SHA256SUMS` passes (15 OK).
- Regenerating (line 81) now says to run the four consuming suites, and that regenerating changes `MIGRATED_HA_RCAC_SUBJECT_KEY_ID` in `legacy_migration_certificate_chain_e2e.rs`. It gives the Python line that derives the new value.
- Consumers (lines 83-88) lists `legacy_migration_certificate_chain.rs` and `legacy_migration_certificate_chain_e2e.rs` with what each checks, in place of the bullet that said ticket 28 reads the set.
- Pending Differences (line 69) still listed the subjects, so it now ends "On 2026-11-11 ticket 28 removed the subject entries, which now match."

**Item 4: the subject assertion in my e2e suite.**
- The new test `python_matter_server_rcac_and_icac_keep_their_subjects_for_new_devices` in `crates/matter-rs-server/tests/legacy_migration_certificate_chain_e2e.rs` migrates `storage-ha` and commissions a new device. That device must receive an RCAC and an ICAC whose `subject`, `issuer`, and `public_key` equal the TLV forms in `expected/fabric-certificates.json`, and the set must stay byte-identical.
- The pre-fix copy:
  - `git archive ac9937e`, plus the set, the current `crates/matter-rs-server/tests/support/mod.rs` (`ac9937e` plus the appended helpers only), and my e2e file reduced to this test, `start_storage_ha`, and `STORAGE_HA`, copied verbatim. The other two tests cannot compile there, because they read report fields that the fix adds.
  - It built against a private clone of upstream beside it, detached at `438b9371650e382886cba351809ca5d3fbd28310`, which printed `## HEAD (no branch)` and `438b937`, clean, before and after the run.
  - Following rule 12, every file of the copy was touched first and the build used a fresh target dir. The command added `--locked --offline`.
- Result: `cargo test -p matter-rs-server --test legacy_migration_certificate_chain_e2e` gave 0 passed, 1 failed. The panic was at line 64 of the copy, so the binary was the copy's:
  ```text
  rcac `subject`: the new device received [["matter-fabric-id","0000000000000002"],["matter-rcac-id","0000000000000001"]], python-matter-server issued [["matter-rcac-id","0000000000000001"]]
  icac `subject`: the new device received [["matter-fabric-id","0000000000000002"],["matter-icac-id","0000000000000002"]], python-matter-server issued [["matter-icac-id","0000000000000002"]]
  ```
  `issuer` and `public_key` matched before the fix as well, as the triage expected. A first run from the same copy, before the files were touched, failed the same way.
- I made the copy by hand, not with `scripts/run-with-pinned-upstream.sh` (rule 11): my brief forbids the script, and the script copies either this working tree, which has the fix, or a commit, which lacks the test. The copy, the clone, and their target dirs are deleted.

**Results after the remediation.** Upstream printed `## main` and `e65bd8d` before and after each run, with uncommitted changes only under its `.scratch/` (docs). So these results are informational, and the pinned gate at `438b937` decides.
- `rs-matter-ws-controller`:
  - `legacy_migration_certificate_chain`: 4 passed;
  - `compat_python_matter_server_chip_config`: 3 passed;
  - `config_legacy_and_loaders`: 7 passed;
  - `compat_persisted_formats`: 7 passed.
- `matter-rs-server`:
  - `legacy_migration_certificate_chain_e2e`: 3 passed;
  - `compat_python_matter_server_storage_e2e`: 5 passed;
  - `compat_golden_storage_e2e`: 2 passed, 1 ignored;
  - `legacy_octet_string_migration_e2e`: 2 passed;
  - `legacy_migration_fidelity_e2e`: 9 passed;
  - `legacy_float_migration_e2e`: 4 passed;
  - `migrated_node_attributes_e2e`: 2 passed;
  - `e2e_matter_server` filtered to `e2e_legacy_python_migration_writer_sync_and_startup_directory_ingestion`: 1 passed.
- `rs-matter-ws-client`: `repo_guardrails` 56 passed, 1 ignored, also when rerun after this comment was written; `dependency_guardrails` 30 passed.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `CARGO_TARGET_DIR=target/agent-28/msrv cargo +1.92 check -p rs-matter-ws-controller -p matter-rs-server --all-targets --locked`: clean.
- `rustfmt --edition 2024 --check` on `legacy.rs`, both `support/mod.rs` files, and the four suites: clean.
- `sha256sum -c SHA256SUMS` in `fixtures/compat/python-matter-server-8.1.2` (15 OK) and `fixtures/compat/golden-storage`: OK. No manifest or `Cargo.lock` changed, and no file I touched has an em or en dash.

**Deviations, and why.**
- The module doc of ticket 44's `crates/rs-matter-ws-controller/tests/support/mod.rs` (lines 17-19) said the module uses `std` only. That became untrue with the new helpers, so it now says that the scratch directories use `std` only and that the set's helpers also use `serde_json`, `hex`, and the certificate types of `rs-matter-controller`.
- A TLV decode error inside a Matter TLV certificate is now a `LegacyMigrationError::Certificate` that reads "Matter TLV certificate is not valid TLV: ..." instead of a `Tlv` error, so that every certificate message starts with its form (item 2). `with_certificate_context` still prefixes both variants.
- Two helpers moved into `support` beyond those the review named (`prepare_python_matter_server_storage` and `commission_new_device`), because two suites need them.

**Proposed doc text, final.** It replaces the Proposed doc text of the closing comment above. In the ADR-0003 amendment, only the second Decision bullet and the second Enforcement bullet changed; the deployment note is unchanged; the `CODING_STANDARDS.md` sentence is new. I edited no ADR or guide.
- `docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md`, a new amendment at the end:
  > ## Amendment (2026-11-11): Migration Reads the Legacy Data Store's Certificates as They Are, Keeps Their Subjects, and Reports the Key Identifier Gap
  >
  > On 2026-11-11 we made first-start migration read the certificates of the Legacy Data Store as they are and keep their subjects in the RCAC and ICAC it re-mints (ticket 28, `.scratch/matter-rs-server/issues/28-migration-re-mints-rcac-icac-with-different-key-identifiers.md`, on the evidence of research 04, finding F2, and of ticket 32's python-matter-server 8.1.2 fixture set), refining steps 2 and 3 of Architectural Guardrail 3. Until then the Matter TLV decoder read extension tags 2 and 3 as the key identifiers, which are key usage and extended key usage, and derived both identifiers from the certificate's own key, and the X.509 decoder derived them, defaulted serial and validity, and zeroed the signature. The re-minted RCAC and ICAC carried the Fabric ID in their subjects. Everything else in this ADR stands.
  >
  > - **Decision**:
  >   - `ChipConfigData` decodes the Matter TLV certificates (`f/<idx>/r`, `f/<idx>/i`, `f/<idx>/n`) and the X.509 DER CA certificates (`ExampleCARootCert<N>`, `ExampleCAIntermediateCert<N>`) with the fields they hold: serial, issuer and subject Matter attributes, validity, public key, subject and authority key identifiers (TLV extension tags 4 and 5; X.509 extensions 2.5.29.14 and 2.5.29.35), and signature (raw `r || s`). A not-after of 0, X.509 `99991231235959Z`, is 0, no well-defined expiration.
  >   - A certificate that is not valid Matter TLV or DER, that lacks one of these fields, or that holds one of the wrong shape fails migration before anything is written, with a `LegacyMigrationError::Certificate` that names the `chip.json` file, the `sdk-config` key, the form (Matter TLV or X.509), and the field or the fault. Nothing is derived or defaulted.
  >   - `LegacyDataInjector::inject_fabric_credentials` still re-mints the RCAC and ICAC with the Legacy Data Store's CA keys, now with the subject of the certificate each replaces, which for python-matter-server carries no Fabric ID. So the subject and issuer DNs of the RCAC, ICAC, and controller NOC are the ones that Commissioned Nodes hold. Their key identifiers, serials, validity (`rs-matter-controller`'s default, 2022-03-07 to 2042-03-07), and signatures are what `rs-matter-controller` mints.
  >   - `LegacyMigrationReport` records `legacy_rcac_subject_key_id` and `migrated_rcac_subject_key_id`. While they differ, migration logs one warning with the Fabric ID, the compressed Fabric ID, and both identifiers.
  > - **Rationale**:
  >   - A CHIP device finds a certificate's issuer by subject DN and key identifier (CHIP SDK `src/credentials/CHIPCert.cpp:404-445` at `v1.4.2.0`). The DN is the half of that match that this repository controls. Matching key identifiers and signatures need `rs-matter-controller` to issue SHA-1 key identifiers, take explicit ones or adopt an existing chain, and sign the X.509 form (the three upstream items of ticket 28).
  >   - Keeping the python-matter-server RCAC and ICAC verbatim, as matterjs-server does, fails `SelfManagedAuthority::from_metadata`, which verifies signatures over its own TBS. Re-minting with the CHIP SDK key identifiers loads, but every NOC that `rs-matter-controller` issues afterwards fails `CertRef::verify_signed_by`.
  >   - Serial and validity play no part in chain building. Copying the CHIP SDK's validity would end the migrated Fabric on 2030-12-30.
  >   - The CHIP SDK refuses a certificate without both key identifiers (`src/credentials/CHIPCert.cpp:141-144`), so python-matter-server never ran a Fabric with one, and an identifier made up for it would misreport what devices hold.
  > - **Enforcement**:
  >   - `crates/rs-matter-ws-controller/tests/legacy_migration_certificate_chain.rs` decodes both `chip.json` files of `fixtures/compat/python-matter-server-8.1.2/` against `expected/fabric-certificates.json`. It checks the TLV forms of every RCAC, ICAC, and NOC, and the DER CA certificates, whose signatures verify over their own TBS bytes. It also rejects certificates without a key identifier before migration writes, and decodes a not-after of 0 as 0 in both forms.
  >   - `crates/matter-rs-server/tests/legacy_migration_certificate_chain_e2e.rs` checks that a device commissioned after `storage-ha` migrates receives an RCAC and an ICAC with the subjects, issuers, and public keys of `expected/fabric-certificates.json`. It pins the report fields and the one warning for `storage-ha`, and equal fields without a warning for the golden storage set.
  >   - `PENDING` in `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs` no longer lists the RCAC and ICAC subjects; it still lists their serial, validity, and key identifiers.
  > - **Consequences**:
  >   - Devices that python-matter-server commissioned still cannot validate the migrated Controller's NOC chain until `rs-matter-controller` changes. This is latent while the `VirtualFabricNetwork` does not validate chains as a device does, and the warning makes it visible on every migrated installation.
  >   - Stores migrated before this amendment keep an RCAC and ICAC with the Fabric ID in their subjects, and devices commissioned since then hold that RCAC.
  >   - A `chip.json` with a certificate that the CHIP SDK itself would refuse now fails startup instead of migrating with made-up identifiers.
- `docs/deployment.md`, a bullet in a "Behavior Changes on 2026-11-11" section:
  > - **Migrated Fabric certificates keep python-matter-server's subject names, and the key identifier gap is reported** (ticket 28): migration reads the certificates in `chip.json` as they are. When one lacks a field such as a key identifier, startup fails with an error that names the file, the certificate, and the field, instead of migrating with an identifier made up for it. The RCAC and ICAC that migration re-mints keep the python-matter-server subject names, without a Fabric ID. Their key identifiers, serials, validity, and signatures are still `rs-matter-controller`'s, so devices that python-matter-server commissioned cannot yet validate this Matter Server's certificate chain. Migration logs a warning that names both RCAC key identifiers, and `LegacyMigrationReport` records them (ADR-0003, 2026-11-11 certificate amendment).
- `CODING_STANDARDS.md`, Section 5, after the list of helpers in its bullet on the shared harness (line 118 on 2026-11-11):
  > Suites that read the python-matter-server 8.1.2 set (`fixtures/compat/python-matter-server-8.1.2/`) take its directory (`python_matter_server_set_dir`), its expectations (`read_python_matter_server_expected`), and the certificate comparisons (`certificate_fields`, `expected_certificate_field`) from that harness, and in `crates/rs-matter-ws-controller/tests/` from that crate's `tests/support/mod.rs`; end-to-end suites also take scratch copies of its storages (`prepare_python_matter_server_storage`) and a device commissioned on the migrated Fabric (`commission_new_device`) from it.

**Open questions.**
1. The final Proposed doc text above, for the docs pass. If ticket 44 proposes its own `CODING_STANDARDS.md` text for the `rs-matter-ws-controller` harness, the third item belongs next to it.
2. Follow-up candidate, now sharper: `DerReader` could also serve `loaders.rs`, which keeps its own partial X.509 walk (`find_x509_skid_extension`, `extract_printable_subject_from_tbs`). That refactor touches `loaders.rs` and `lib.rs`, outside this ticket.
3. Unchanged from the closing comment: once upstream issues CHIP SDK key identifiers, `MIGRATED_HA_RCAC_SUBJECT_KEY_ID` and the warning test must change, and ticket 32's `PENDING` key identifier rows must go.
