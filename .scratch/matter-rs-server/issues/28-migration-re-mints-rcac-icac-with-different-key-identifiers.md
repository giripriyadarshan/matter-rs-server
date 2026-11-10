# Keep the python-matter-server Certificate Chain Recognizable When Migrating the Legacy Data Store

Status: ready-for-agent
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

- `crates/rs-matter-ws-controller/src/legacy.rs`: only `decode_chip_spec_tlv_cert`, `decode_asn1_der_matter_cert` and new private helpers next to them, `LegacyDataInjector::inject_fabric_credentials`, and one new field in `LegacyMigrationReport`
- `crates/rs-matter-ws-controller/tests/legacy_migration_certificate_chain.rs` (new)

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
