# RustCrypto and rand-family Upgrade Research (matter-rs-server)

On 2026-11-10, this report was produced by a read-only research subagent from primary sources and returned inline (the agent could not write files); the Chief of Staff persisted it verbatim below.

## SUMMARY (under 25 lines)
1. **MSRV: safe for 1.92.** All 7 targets are final releases (max_stable == max_version). The simulated 47-crate closure tops out at rust-version 1.88 (sha2 0.11.1), then 1.87 (elliptic-curve 0.14.3, crypto-bigint 0.7.11, ctutils 0.4.8); everything else is 1.85. Resolver 3 falls back automatically if a future patch exceeds 1.92.
2. **Must move together:**
   - sha2 0.11 + hmac 0.13 + hkdf 0.13 (digest 0.11.2+).
   - p256 0.14 brings elliptic-curve 0.14, ecdsa 0.17, sec1 0.8, pkcs8 0.11, sha2 ^0.11, rand_core ^0.10.
   - chacha20poly1305 0.11 brings aead 0.6, cipher 0.5, chacha20 0.10.2, poly1305 0.9 (self-contained).
   - getrandom 0.4 + rand_core 0.10.
   - Mixed sets resolve in Cargo (two digest majors coexist) but fail to compile at use sites.
   - `../matter-rs/crates/rs-matter-controller` (path dep, the real user of hmac/hkdf/p256/chacha20poly1305/getrandom) pins the old versions too, so both manifests must move.
3. **Top breaking changes:**
   - GenericArray becomes `hybrid_array::Array`; `Key::from_slice` is deprecated and panicking, and digests lose `{:x}`.
   - hmac needs `KeyInit` imported for `new_from_slice`.
   - rand_core 0.10 has no OsRng and no `getrandom`/`os_rng` feature (use `getrandom::SysRng` + `UnwrapErr`, or `Generate::generate()`).
   - `getrandom::getrandom` becomes `getrandom::fill`.
   - `p256::EncodedPoint` becomes `Sec1Point`, and `VerifyingKey::to_encoded_point` is removed outright.
   - `AeadInPlace` becomes `AeadInOut`, and chacha20poly1305 zeroize-on-drop is now opt-in.
   - Many Cargo features were removed.
4. **Byte compatibility: yes.** The RFC 8439, 5869, 4231, FIPS 180-4 and RFC 6979 vectors are identical in old and new test suites, and PKCS#8 and SPKI encodings are unchanged. Two deltas:
   - SEC1 private-key DER now embeds the curve OID; old DER still parses.
   - RFC 6979 digest reduction changes about 1 in 2^32 deterministic signatures; they are still valid.
5. **generic-array: your pin explanation is confirmed.** crypto-common 0.1.7 declares `generic-array = "=0.14.7"` (upstream PR #2088). 0.14.8 only added deprecation warnings and 0.14.9 only fixed check-cfg emission; no runtime code changed. The new stack has no generic-array at all (hybrid-array instead), so it drops out of the lock once every manifest migrates.

---

# FULL REPORT: RustCrypto and rand-family upgrade research (as of 2026-11-10)

## 0. Method, sources, caveats
- **Sources (primary only):**
  - crates.io API: `https://crates.io/api/v1/crates/<name>/<version>` and `.../dependencies`.
  - The sparse index Cargo itself reads: `https://index.crates.io/<prefix>/<name>`.
  - Published crate tarballs: `https://crates.io/api/v1/crates/<name>/<version>/download`. Every file is browsable at `https://docs.rs/crate/<name>/<version>/source/<path>`, and the line numbers below refer to those files.
  - Upstream CHANGELOGs, PRs and issues, the Cargo book, RustSec advisory-db, and docs.rs build status (`https://docs.rs/crate/<name>/<version>/status.json`).
- **Resolution** was simulated in memory from the sparse index:
  - Yanked versions and prereleases are skipped.
  - The Rust-1.92 fallback works as in resolver 3.
  - Features and optional deps are honoured, across all targets.
  - Validation: the same script on the OLD requirement set reproduced all 42 crates of the closure in `/home/gp/Projects/matter-rs-server/Cargo.lock` exactly (0 diffs, including generic-array 0.14.7).
- **Not done:**
  - Nothing was compiled, because no scratch project may be created. API statements come from reading published sources.
  - Items marked "(inferred)" were not compiled.

## 1. Finality, dates, rust-version, edition
Evidence: `https://crates.io/api/v1/crates/<name>` (max_version == max_stable_version), `https://crates.io/api/v1/crates/<name>/<version>`, and docs.rs `status.json` (doc_status true for all rows).

| crate | lock -> latest | final? | published (UTC) | rust-version | edition |
|---|---|---|---|---|---|
| chacha20poly1305 | 0.10.1 -> 0.11.0 | yes | 2026-06-28 | 1.85 | 2024 |
| hkdf | 0.12.4 -> 0.13.0 | yes | 2026-03-30 | 1.85 | 2024 |
| hmac | 0.12.1 -> 0.13.0 | yes | 2026-03-29 | 1.85 | 2024 |
| p256 | 0.13.2 -> 0.14.0 | yes (rc.0 to rc.15 first; rc.15 was 2026-06-29) | 2026-07-03 | 1.85 | 2024 |
| sha2 | 0.10.9 -> 0.11.1 | yes | 2026-10-12 (0.11.0: 2026-03-25, rv 1.85) | 1.88 | 2024 |
| rand_core | 0.6.4 -> 0.10.1 | yes | 2026-04-13 (0.10.0: 2026-02-01) | 1.85 | 2024 |
| getrandom | 0.2.17 -> 0.4.3 | yes | 2026-06-17 (0.4.0: 2026-02-02) | 1.85 | 2024 |
| generic-array | 0.14.7 -> 0.14.9 | yes (the 1.x line also exists, up to 1.4.5) | 2025-10-13 | none | none |

Old versions: chacha20poly1305 0.10.1, hkdf 0.12.4, hmac 0.12.1, p256 0.13.2 (rv 1.65), sha2 0.10.9 declare no rust-version, except p256 0.13.2.

**Key transitive crates** (resolved closure; source `https://index.crates.io/...` plus the crates.io version JSON):

| crate | version | published | rv | edition |
|---|---|---|---|---|
| digest | 0.11.3 | 2026-05-03 | 1.85 | 2024 |
| crypto-common | 0.2.2 | 2026-05-19 | 1.85 | 2024 |
| hybrid-array | 0.4.15 | 2026-09-08 | 1.85 | 2024 |
| block-buffer | 0.12.1 | 2026-06-11 | 1.85 | 2024 |
| inout | 0.2.6 | 2026-11-07 | 1.85 | 2024 |
| cipher | 0.5.2 | 2026-05-19 | 1.85 | 2024 |
| aead | 0.6.1 | 2026-06-17 | 1.85 | 2024 |
| universal-hash | 0.6.1 | 2026-02-27 | 1.85 | 2024 |
| chacha20 | 0.10.2 | 2026-08-27 | 1.85 | 2024 |
| poly1305 | 0.9.1 | 2026-07-08 | 1.85 | 2024 |
| elliptic-curve | 0.14.3 | 2026-10-25 | **1.87** | 2024 |
| ecdsa | 0.17.0 | 2026-07-02 | 1.85 | 2024 |
| primeorder | 0.14.0 | 2026-07-03 | 1.85 | 2024 |
| primefield | 0.14.0 | 2026-06-24 | 1.85 | 2024 |
| sec1 | 0.8.1 | 2026-03-31 | 1.85 | 2024 |
| pkcs8 | 0.11.0 | 2026-04-27 | 1.85 | 2024 |
| der | 0.8.3 | 2026-10-25 | 1.85 | 2024 |
| spki | 0.8.1 | 2026-10-05 | 1.85 | 2024 |
| rfc6979 | 0.6.0 | 2026-06-30 | 1.85 | 2024 |
| signature | 3.0.0 | 2026-05-02 | 1.85 | 2024 |
| ff | 0.14.0 | 2026-05-30 | 1.85 | 2021 |
| group | 0.14.0 | 2026-06-01 | 1.85 | 2021 |
| wnaf | 0.14.1 | 2026-09-03 | 1.85 | 2024 |
| crypto-bigint | 0.7.11 | 2026-11-08 | **1.87** | 2024 |
| ctutils | 0.4.8 | 2026-11-02 | **1.87** | 2024 |
| cmov | 0.5.4 | 2026-05-28 | 1.85 | 2024 |
| cpufeatures | 0.3.1 (target-only) | 2026-08-26 | 1.85 | 2024 |
| zeroize | 1.9.1 | 2026-10-06 | 1.85 | 2024 |

Remaining closure crates:
- const-oid 0.10.2, base16ct 1.0.0, base64ct 1.8.3, pem-rfc7468 1.0.0, cpubits 0.1.1: rv 1.85.
- typenum 1.20.1: 1.41. cfg-if 1.0.5: 1.32. num-traits 0.2.19: 1.60 (pulled by crypto-bigint). autocfg 1.5.1: 1.0.
- libc 0.2.191 (target-only): 1.65. r-efi 6.0.0 (target-only): 1.68. subtle 2.6.1: none declared.

**Verdict: everything is compatible with Rust 1.92.**
- The maximum rust-version in the closure is 1.88, from sha2 0.11.1. Its CHANGELOG says "MSRV bumped to 1.88 (#926)": `https://github.com/RustCrypto/hashes/blob/master/sha2/CHANGELOG.md`.
- elliptic-curve 0.14.2 raised its MSRV to 1.87 ("Bump crypto-bigint/ctutils; MSRV 1.87"): `https://github.com/RustCrypto/traits/blob/master/elliptic-curve/CHANGELOG.md`.
- This matches your dry run. The Cargo book says resolver 3 (`fallback`) prefers versions with rust-version <= yours, and only picks an incompatible version if nothing else matches: `https://doc.rust-lang.org/cargo/reference/resolver.html#rust-version`, and "Resolver versions" on the same page.
- "Locking 0 packages" is expected. Your requirements (`^0.10`, `^0.12`, ...) exclude the newer semver-incompatible versions, which are only reported as "available" (`https://doc.rust-lang.org/cargo/reference/resolver.html#version-requirements`). Cargo.toml edits are required.
- **Patch releases may raise MSRV.** "Relax MSRV policy and allow MSRV bumps in patch releases" appears in the CHANGELOGs of chacha20poly1305 0.11.0, hmac 0.13.0, p256 0.14.0 and sha2 0.11.0, and it has already happened (above). With rust-version 1.92 and resolver 3 the lock falls back automatically.
- **Yanked versions Cargo skips.**
  - digest 0.11.0/0.11.1, crypto-common 0.2.0, cipher 0.5.0, der 0.8.0, inout 0.2.0/0.2.3.
  - chacha20 0.10.0/0.10.1: UB in the SSE2 backend, fixed in 0.10.2 (`https://github.com/RustCrypto/stream-ciphers/pull/583`, `https://github.com/RustCrypto/stream-ciphers/issues/579`).
  - crypto-bigint 0.7.6 to 0.7.8 (0.7.8 yanked for a breaking change, per `https://docs.rs/crate/crypto-bigint/0.7.11/source/CHANGELOG.md`).
  - hmac 0.13.0 requires digest ^0.11.2 for this reason (`https://crates.io/api/v1/crates/hmac/0.13.0/dependencies`).
- **Very fresh patches** will be selected: inout 0.2.6 (2026-11-07), crypto-bigint 0.7.11 (2026-11-08), ctutils 0.4.8 (2026-11-02).
- **RustSec advisories**:
  - RUSTSEC-2026-0387 (crypto-bigint) lists only `>= 0.7.6` as patched: `https://github.com/rustsec/advisory-db/blob/main/crates/crypto-bigint/RUSTSEC-2026-0387.md`. Your locked crypto-bigint 0.5.5 (via elliptic-curve 0.13.8) has no patched release in its line, so the p256 0.14 upgrade is the remedy. I did not run cargo-audit.
  - ctutils RUSTSEC-2026-0385 and cmov RUSTSEC-2026-0003 are patched at `>= 0.4.4`; the versions that will be selected (0.4.8, 0.5.4) are above that.
  - Advisories for chacha20, generic-array, rand_core and sha2 in advisory-db concern old versions only.

## 2. Breaking changes relevant to typical use

### 2.1 GenericArray to hybrid_array::Array (cross-cutting)
- `chacha20poly1305::{Key, Nonce, XNonce, Tag}` are now `Array<u8, U32/U12/U24/U16>`: `https://docs.rs/crate/chacha20poly1305/0.11.0/source/src/lib.rs` L171-186. `aead::Nonce<A>` and `aead::Tag<A>` are Array aliases (`https://docs.rs/crate/aead/0.6.1/source/src/lib.rs` L103, L106). `crypto_common::Key<B>` is an Array alias (`https://docs.rs/crate/crypto-common/0.2.2/source/src/lib.rs` L47). Digest `Output<T>` is the same Array type (digest lib.rs L71).
- `Array::from_slice`, `from_mut_slice` and `clone_from_slice` still exist but are `#[deprecated(since = "0.2.0")]` and panic on a length mismatch: `https://docs.rs/crate/hybrid-array/0.4.15/source/src/lib.rs` L1057-1091. Prefer these (same file):
  - `From<[T; N]> for Array` (L747-755), e.g. `Key::from(master_key_array)` and `Nonce::from(nonce_array)`.
  - `TryFrom<&[T]> for &Array` (L951-965).
  - `KeyInit::new_from_slice` (crypto-common L169-173).
- `Array` derefs to `[T]` (L718-728) and implements `AsRef<[T]>` (L588). So `hex::encode(output)`, `&output[..16]` and `copy_from_slice(&output)` keep compiling.
- No `LowerHex`, `UpperHex` or `Display` exists for `Array` (no match in any hybrid-array 0.4.15 `src/*.rs`). GenericArray 0.14 had them (`https://docs.rs/crate/generic-array/0.14.7/source/src/hex.rs` L27, L67), so `format!("{:x}", Sha256::digest(..))` stops compiling; use `hex::encode`. The sha2 0.11.1 README compares with `hex_literal::hex!` instead.

### 2.2 chacha20poly1305 0.11 / aead 0.6 / KeyInit
- **Unchanged shape:**
  - `ChaCha20Poly1305::new(&Key)` and `KeyInit::new_from_slice(&[u8]) -> Result<Self, InvalidLength>` (crypto-common L159-173).
  - `Aead::encrypt(&self, &Nonce<Self>, impl Into<Payload>) -> Result<Vec<u8>>` and `decrypt` (aead L158-190; needs `alloc`, in chacha20poly1305's default features).
  - `Payload { msg, aad }` (aead L420-436).
  - Imports `chacha20poly1305::aead::{Aead, KeyInit, Payload}` still work (re-exports at chacha20poly1305 L149; the 0.11.0 tests use them, `tests/lib.rs` L108-111).
- **In-place:** `AeadInPlace` is replaced by `AeadInOut` (`encrypt_in_place(.., &mut dyn Buffer)`, `encrypt_inout_detached`, `decrypt_inout_detached`; aead L220-317). The old trait remains as deprecated with a blanket impl (L319-410). If both traits are imported, `encrypt_in_place` is probably ambiguous (inferred).
- **Removed or deprecated** (`https://github.com/RustCrypto/traits/blob/master/aead/CHANGELOG.md` 0.6.0, `.../crypto-common/CHANGELOG.md`):
  - `AeadCore::generate_nonce` is gone; use `Nonce::<A>::generate()` via the `Generate` trait (aead L66-76; needs the `getrandom` feature, which is a chacha20poly1305 default).
  - `KeyInit::generate_key(rng)` is deprecated in favour of `Key::generate()` / `Key::generate_from_rng` (crypto-common L175-189; `https://docs.rs/crate/crypto-common/0.2.2/source/src/generate.rs` L8-46).
  - `CiphertextOverhead`, `AeadMut*` and `stream` (now the aead-stream crate) are removed, as is `heapless` (to be re-added later).
- **Key zeroization is now opt-in.** 0.10.1 always zeroizes the key on Drop (`https://docs.rs/crate/chacha20poly1305/0.10.1/source/src/lib.rs` L292-301; zeroize is a hard dependency). 0.11.0 does it only under `#[cfg(feature = "zeroize")]` (0.11.0 lib.rs L296-307, L318-319; `zeroize` is not in `default`). Use `chacha20poly1305 = { version = "0.11", features = ["zeroize"] }` to keep the old behaviour.
- **Layout is unchanged:** `TAG_POSITION = Postfix` (L255), so ciphertext||tag with a 12-byte nonce.
- **Other changelog items:** a `bytes` feature passthrough was added; edition 2024; MSRV 1.85 (`https://github.com/RustCrypto/AEADs/blob/master/chacha20poly1305/CHANGELOG.md`).

### 2.3 sha2 0.11 / digest 0.11
- `use sha2::{Digest, Sha256}` still works (sha2 lib.rs L19). `Sha256::digest(impl AsRef<[u8]>) -> Output<Self>`, `new`, `update`, `finalize` are unchanged (`https://docs.rs/crate/digest/0.11.3/source/src/digest.rs` L17-56); the output is `Array<u8, U32>`.
- `Sha256` etc. are now newtypes (`buffer_fixed!`, sha2 L34-68; CHANGELOG #678). `compress256` moved to `block_api`.
- Features removed: `std`, `asm`, `asm-aarch64`, `compress`, `force-soft`, `force-soft-compact`, `loongarch64_asm`; `default = ["alloc","oid"]`, `zeroize` added (`https://crates.io/api/v1/crates/sha2/0.11.1`).
- digest 0.11 removed `Mac::new`, `Mac::new_from_slice` and `Mac::generate_key`, renamed `core_api` to `block_api`, and dropped the io Read/Write impls (`https://github.com/RustCrypto/traits/blob/master/digest/CHANGELOG.md`).

### 2.4 hmac 0.13
- `Hmac<D: EagerHash>` is now a newtype, not an alias (`https://docs.rs/crate/hmac/0.13.0/source/src/lib.rs` L37). `HmacReset` and `SimpleHmacReset` were added, and the `std` and `reset` features were removed (`https://github.com/RustCrypto/MACs/blob/master/hmac/CHANGELOG.md`).
- `hmac` re-exports `KeyInit` and `Mac` (L20). **Required:** `use hmac::{Hmac, KeyInit, Mac}` for `Hmac::<Sha256>::new_from_slice(key)`; the README shows it (`https://docs.rs/crate/hmac/0.13.0/source/README.md` L44-52, L72-87). 0.12.1 only needed `Mac`.
- Still the same:
  - `Mac::update(&mut self, &[u8])`, `finalize() -> CtOutput`, `into_bytes()`, `verify_slice(&[u8]) -> Result<(), MacError>` (`https://docs.rs/crate/digest/0.11.3/source/src/mac.rs` L15-81; `into_bytes` is now `&self`, L205-209).
  - `new_from_slice` still accepts any key length (`https://docs.rs/crate/hmac/0.13.0/source/src/block_api.rs` L46-54).
- `finalize_reset` and `reset` need `HmacReset`.

### 2.5 hkdf 0.13
- `Hkdf<H>` is an alias for `GenericHkdf<Hmac<H>>` (`https://docs.rs/crate/hkdf/0.13.0/source/src/lib.rs` L25-27). The API is the same:
  - `new(Option<&[u8]>, &[u8]) -> Self` (L94)
  - `from_prk(&[u8]) -> Result<Self, InvalidPrkLength>` (L104)
  - `extract` (L117)
  - `expand(&self, info, &mut [u8]) -> Result<(), InvalidLength>` (L174)
  - the 255*HashLen limit (L138)
- It is bounded on `HmacImpl for Hmac<H: EagerHash>` (`.../src/hmac_impl.rs` L21), so `H` must come from digest 0.11.
- The `std` feature is removed (`https://github.com/RustCrypto/KDFs/blob/master/hkdf/CHANGELOG.md`).

### 2.6 p256 0.14 / elliptic-curve 0.14 / ecdsa 0.17

| area | 0.13 (current) | 0.14 (target) | evidence |
|---|---|---|---|
| point alias | `p256::EncodedPoint` | `p256::Sec1Point`; no `EncodedPoint` anywhere in p256 0.14.0 | p256 0.13.2 `src/lib.rs` L141; 0.14.0 `src/lib.rs` L122 |
| point traits | `ToEncodedPoint::to_encoded_point`, `FromEncodedPoint` | `ToSec1Point::to_sec1_point`, `FromSec1Point`; old names survive only as deprecated shims on these traits | elliptic-curve 0.14.3 `src/sec1.rs` L27-31, L36-140 |
| `VerifyingKey` point I/O | `to_encoded_point`, `from_encoded_point` | `to_sec1_point`, `from_sec1_point`; old names removed, no alias | ecdsa 0.16.9 `src/verifying.rs` L109, L117; 0.17.0 `src/verifying.rs` L104, L113 (no `encoded_point` in any 0.17.0 src) |
| SecretKey bytes | `from_bytes`, `from_slice` (24 to 32 bytes, left-pad), `to_bytes` | unchanged; `FieldBytes` is `Array<u8, U32>` | 0.14.3 `src/secret_key.rs` L137, L164-182, L185 |
| SEC1 DER and PEM | `from_sec1_der(..)` returns `elliptic_curve::Result` | returns `DecodeResult` (`DecodeError`); new `from_der` (PKCS#8 then SEC1) and `from_pem` | L215-266, L274-281 |
| PKCS#8 / PEM | `pkcs8::DecodePrivateKey::from_pkcs8_der/_pem`, `EncodePrivateKey` via `p256::pkcs8` | same names (pkcs8 0.11); `PrivateKeyInfo` becomes `PrivateKeyInfoRef`; p256 `pem` implies `pkcs8` | `https://docs.rs/crate/pkcs8/0.11.0/source/src/traits.rs` L25-56, L120-144; `https://docs.rs/crate/p256/0.14.0/source/README.md` |
| PublicKey | `from_sec1_bytes`, `to_sec1_bytes` (65-byte uncompressed for P-256), SPKI, `FromStr` | unchanged | `src/public_key.rs` L126-149, L403-497 |
| random keys | `SecretKey::random(&mut OsRng)`, `SigningKey::random(&mut OsRng)` | deprecated; use `SigningKey::generate()` (needs `getrandom`, in p256's default `std`) or `generate_from_rng(&mut rng)` (rand_core 0.10 `CryptoRng`) | `src/secret_key.rs` L359-363, L406-417; ecdsa `src/signing.rs` L123-139; p256 `src/ecdsa.rs` L19-43 |
| sign / verify | `Signer::sign`, `Verifier::verify` | unchanged (signature 3.0.0) | ecdsa `src/signing.rs` L176-188; `src/verifying.rs` L166-170 |
| Signature | `to_bytes`, `from_slice`, `from_der`, `to_der`; `normalize_s() -> Option` | same names; `to_bytes()` is `Array<u8, U64>`; `normalize_s()` is infallible | ecdsa `src/lib.rs` L200-276, L305; CHANGELOG #780 |
| ECDH (not enabled today) | `EphemeralSecret::random(&mut OsRng)` | `EphemeralSecret::generate()`, new `SecretKey::diffie_hellman`, `SharedSecret::extract` returns `hkdf 0.13` `Hkdf<D>` | `src/ecdh.rs` L61-70, L93-141, L216 |
| digest binding | `DigestPrimitive` | `DigestAlgorithm` (`sha256` feature uses `sha2 ^0.11`) | ecdsa CHANGELOG #996; p256 `src/ecdsa.rs` L71-74 |

- Changelogs: `https://github.com/RustCrypto/traits/blob/master/elliptic-curve/CHANGELOG.md`, `https://github.com/RustCrypto/signatures/blob/master/ecdsa/CHANGELOG.md`, `https://github.com/RustCrypto/elliptic-curves/blob/master/p256/CHANGELOG.md`.
- Other breaking items from those changelogs: `SecretKey::new` became fallible and was renamed `from_scalar`; `ScalarPrimitive` became `ScalarValue`; `FieldBytesEncoding` was replaced by `C::FIELD_ENDIANNESS`; PKCS#8 blanket impls for the SEC1 traits were removed; JWK, hash2curve and oprf left the crate.
- **Parsing strictness in the DER stack:**
  - der 0.8.2 returns an error on nested trailing data.
  - der 0.8.3 requires a SEQUENCE in `Document::decode`.
  - der 0.8.1 caps nesting depth at 64.
  - Source: `https://github.com/RustCrypto/formats/blob/master/der/CHANGELOG.md`. Malformed DER that older versions tolerated may now be rejected.

### 2.7 OsRng, RngCore/CryptoRng, getrandom

| version | OsRng location | fallibility | evidence |
|---|---|---|---|
| rand_core 0.6.4 | `rand_core::OsRng` behind feature `getrandom` | `RngCore` impl panics on failure; `try_fill_bytes` returns `Error` | `https://docs.rs/crate/rand_core/0.6.4/source/src/lib.rs` L49; `src/os.rs` L48-67 |
| rand_core 0.9.5 | `rand_core::OsRng` behind `os_rng` (renamed from `getrandom`), uses getrandom 0.3 | only `TryRngCore` + `TryCryptoRng`, `Error = OsError`; wrap with `.unwrap_err()` for an infallible `RngCore` | `https://docs.rs/crate/rand_core/0.9.5/source/src/os.rs` L46-100; `src/lib.rs` L231-236; CHANGELOG 0.9.0 |
| rand_core 0.10.1 | removed: no `OsRng`, `OsError`, `os_rng`, `std`, getrandom dependency; the crate has no features at all | none | `https://docs.rs/crate/rand_core/0.10.1/source/CHANGELOG.md` (0.10.0 "Removed"); crates.io API `features: {}` |
| replacement | `getrandom::SysRng` (getrandom 0.4, feature `sys_rng`, which depends on `rand_core ^0.10`); `rand::rngs::SysRng` in rand 0.10 | `TryRng` with `Error = getrandom::Error`; infallible wrapper is `rand_core::UnwrapErr(SysRng)` (tuple struct) | getrandom `src/lib.rs` L28-36; `src/sys_rng.rs` L33-55; rand_core `src/unwrap_err.rs` L30; rand 0.10.0 changelog #1697; `Generate::generate()` does exactly this (crypto-common `src/generate.rs` L43-45) |

- rand_core 0.10 renames `RngCore` to `Rng` and `TryRngCore` to `TryRng`. Deprecated alias traits remain (`https://docs.rs/crate/rand_core/0.10.1/source/src/lib.rs` L256-270).
- `Rng: TryRng<Error = Infallible>` (L49) and `CryptoRng: Rng + TryCryptoRng<Error = Infallible>` (L95).
- `TryRng::Error` must be `core::error::Error`. `Rng::unwrap_err` and `UnwrapMut` are removed.
- rand_core 0.9.0 had already replaced `CryptoRngCore` with `CryptoRng: RngCore` and added `TryRngCore` and `TryCryptoRng`.
- **getrandom 0.2.17 to 0.4.3:**
  - `getrandom::getrandom(&mut [u8]) -> Result<(), Error>` (0.2.17 `src/lib.rs` L370) becomes `getrandom::fill(&mut [u8]) -> Result<(), Error>` (0.4.3 `src/lib.rs` L87). This rename happened in 0.3.0 (#532).
  - `fill_uninit`, `u32()` and `u64()` were added (L118, L143, L157).
  - The error type has no `code()` or `From<NonZeroU32>` any more; `raw_os_error()` returns `Option<RawOsError>`; it implements `core::error::Error` and Display (`src/error.rs` L45-53, L115, L210; 0.2.17 `src/error.rs` L18, L74, L94, L154).
  - Changelog: `https://docs.rs/crate/getrandom/0.4.3/source/CHANGELOG.md`.

### 2.8 Cargo feature changes
Source: crates.io version JSON `features` for each version listed.

| crate | removed | added | present now |
|---|---|---|---|
| rand_core | 0.6.4: `getrandom`, `std`, `alloc`, `serde1`; 0.9.5: `os_rng`, `std`, `serde` | none | 0.10.1 has no features |
| getrandom | `custom`, `js`, `rdrand`, `linux_disable_fallback`, `test-in-browser`, `rustc-dep-of-std` | `sys_rng`, `wasm_js` | `std` |
| sha2 | `std`, `asm`, `asm-aarch64`, `compress`, `force-soft`, `force-soft-compact`, `loongarch64_asm` | `alloc` (default), `zeroize` | `oid` |
| hmac | `std`, `reset` | `zeroize` | none |
| hkdf | `std` | implicit `kdf` | none |
| chacha20poly1305 | `std`, `stream`, `heapless` | `arrayvec`, `bytes`, `zeroize` | `alloc`, `getrandom` (default), `rand_core`, `reduced-round` |
| p256 | `bits`, `expose-field`, `jwk`, `voprf` | `getrandom`, `group-digest`, `oprf`, `precomputed-tables` (now in `default`) | `arithmetic`, `ecdsa`, `pem`, `pkcs8`, `ecdh`, `serde`, `sha256`, `digest`, `alloc`, `std`, `hash2curve` |
| ecdsa | `arithmetic`, `signing`, `verifying`, `hazmat` | `algorithm` (RFC 6979 signing), `getrandom`, `der` | `alloc`, `digest`, `pem`, `pkcs8`, `serde`, `std` |
| elliptic-curve | `bits`, `hazmat`, `jwk`, `hash2curve`, `voprf` | `getrandom` | `arithmetic`, `ecdh`, `pem`, `pkcs8`, `serde`, `std`, `alloc` |

- Your p256 feature list (`ecdsa`, `arithmetic`, `pem`) is still valid as written.
- `rand_core = { version = "0.10", features = ["getrandom"] }` fails at resolution, because that feature does not exist.

## 3. Interoperability constraints

| crate | requires (from the crates.io dependency JSON) |
|---|---|
| chacha20poly1305 0.11.0 | aead ^0.6, chacha20 ^0.10, cipher ^0.5, poly1305 ^0.9, zeroize ^1.8 (optional) |
| hkdf 0.13.0 | hmac ^0.13, kdf ^0.1 (optional) |
| hmac 0.13.0 | digest ^0.11.2 |
| sha2 0.11.1 | digest ^0.11, cpufeatures ^0.3 |
| p256 0.14.0 | elliptic-curve ^0.14.1, ecdsa ^0.17, primeorder ^0.14, primefield ^0.14, sha2 ^0.11 (optional); no direct rand_core |
| elliptic-curve 0.14.3 | rand_core ^0.10, digest ^0.11, crypto-common ^0.2, hybrid-array ^0.4.13, sec1 ^0.8, pkcs8 ^0.11, ff/group ^0.14, crypto-bigint ^0.7.8, hkdf ^0.13 (only with `ecdh`) |
| ecdsa 0.17.0 | signature ^3, digest ^0.11, rfc6979 ^0.6, der ^0.8, spki ^0.8 |
| getrandom 0.4.3 | rand_core ^0.10.0 (optional, via `sys_rng`) |

Old pairs: sha2 0.10.9 needs digest ^0.10.7; hmac 0.12.1 needs digest ^0.10.3; hkdf 0.12.4 needs hmac ^0.12.1; p256 0.13.2 needs elliptic-curve ^0.13.1.

**Groups that must move together:**
- **A. digest 0.11 family:** sha2 0.11 + hmac 0.13 + hkdf 0.13. `Hmac<D: EagerHash>` and `HmacImpl for Hmac<H: EagerHash>` use digest 0.11 traits (`https://docs.rs/crate/hkdf/0.13.0/source/src/hmac_impl.rs` L21).
- **B. P-256:** p256 0.14 with ecdsa 0.17, elliptic-curve 0.14, primeorder 0.14, sec1 0.8, pkcs8 0.11, der 0.8, spki 0.8, signature 3 and rfc6979 0.6. If you also use sha2 directly, it unifies at 0.11.x with the copy p256's `ecdsa` feature pulls. Any RNG passed to p256 APIs must be rand_core 0.10.
- **C. AEAD:** chacha20poly1305 0.11 with aead 0.6, cipher 0.5, chacha20 0.10 (resolves to 0.10.2) and poly1305 0.9. It is self-contained at the type level, except that `Key`/`Nonce` are the same `hybrid_array::Array` type as digest outputs, so `Key::from(digest_output)` works only when digest is 0.11.
- **D. RNG:** getrandom 0.4 and rand_core 0.10 (`sys_rng` needs `rand_core ^0.10.0`).

**Mixed sets resolve but do not compile.** Cargo allows semver-incompatible duplicates (`https://doc.rust-lang.org/cargo/reference/resolver.html#version-incompatibility-hazards`); the failure is at the use site (inferred, not compiled):
- hkdf 0.13 + sha2 0.10: `Hkdf<sha2_0_10::Sha256>` fails because `Sha256` lacks the digest 0.11 `EagerHash` impl.
- sha2 0.11 + hmac 0.12: fails for the same reason in reverse.
- hkdf 0.12 + hmac 0.13: Cargo keeps a second hmac 0.12 for hkdf (no failure, just two copies).
- p256 0.14 with a rand_core 0.6 `OsRng`: fails (wrong `CryptoRng` trait).
- rand_core 0.10 with feature `getrandom`: fails at resolution.

**Does the new stack still pull in generic-array? No.**
- The simulated 47-crate closure has none, and none of the crates in the table above (or aead, cipher, poly1305, universal-hash, chacha20, digest, crypto-common, hybrid-array, inout, block-buffer, sec1, pkcs8, der, spki, ff, group, crypto-bigint, wnaf) lists it as a dependency.
- Changelogs confirm the swap ("Replaced generic-array with hybrid-array") in crypto-common 0.2.0, digest 0.11.0, cipher 0.5.0, aead 0.6.0, universal-hash 0.6.0, elliptic-curve 0.14.0, sec1 0.8.0 and chacha20 0.10.0 (the CHANGELOG URLs above).
- Current dependents of generic-array 0.14.7 in your lock: aead 0.5.2, block-buffer 0.10.4, crypto-bigint 0.5.5, crypto-common 0.1.7, elliptic-curve 0.13.8, inout 0.1.4, sec1 0.7.3. All belong to the stacks being replaced.

**Lock-level notes:**
- Your lock already contains chacha20 0.10.2, rand_core 0.10.1, getrandom 0.4.3 and rand 0.10.3 (via quinn-proto and others).
- `ring 0.17.14` depends on getrandom 0.2.17, so a 0.2 entry stays after migration; that is normal.

## 4. Byte-level compatibility
Verdict: for the same inputs, outputs and persisted formats stay readable, with the two exceptions below.

| item | result | evidence |
|---|---|---|
| ChaCha20-Poly1305 (RFC 8439) | unchanged; nonce 12 bytes, ciphertext\|\|tag | The RFC 8439 2.8.2 constants (key 80..9f, nonce 07000000 40..47, tag 1ae10b594f09e26a7e902ecbd0600691) are byte-identical in the 0.10.1 and 0.11.0 test suites (`https://docs.rs/crate/chacha20poly1305/0.11.0/source/tests/lib.rs` L91-131). I also reproduced the vector independently with Python's `cryptography` (same ciphertext and tag). |
| HKDF-SHA256 (RFC 5869) | unchanged | A.1 PRK `077709362c2e32df...b3e5` and OKM `3cb25f25faacd57a...5865` are present in hkdf 0.12.4 `tests/tests.rs` and in 0.13.0 `tests/data/rfc5869_sha256.blb`, and match an independent Python computation. The extract/expand loop and the 255*HashLen limit are the same (0.13.0 lib.rs L138-166). |
| HMAC-SHA256 | unchanged | The same doc vector (key "my secret and secure key", message "input message", tag `97d2a569...fdcd9`) is in the 0.12.1 docs and the 0.13.0 README, and matches Python's `hmac`. The 0.13.0 tests carry RFC 4231 data (`hmac_sha256_rfc4231.blb`). |
| SHA-256 | unchanged | FIPS 180-4; `"hello world"` gives `b94d27b9...cde9` in both versions' docs and matches Python's `hashlib`; known-answer data in `sha256_kat.blb`. |
| P-256 ECDSA determinism (RFC 6979 A.2.5) | same for the standard vectors | The same key and expected r\|\|s for "sample" and "test" appear in p256 0.13.2 `src/ecdsa.rs` L96-112 and 0.14.0 L89-110. P-256 has `NORMALIZE_S = false` (0.14.0 `src/ecdsa.rs` L59-61), and `verify_prehashed` rejects high-S only if `NORMALIZE_S` is true (`https://docs.rs/crate/ecdsa/0.17.0/source/src/hazmat.rs` L142). 0.16.9 had no high-S rejection either, so the accepted signature set is unchanged. |
| SEC1 public key (uncompressed 65 bytes), SPKI DER | unchanged | `COMPRESS_POINTS = false` for P-256 in 0.13.2 `src/lib.rs` L113-116 and 0.14.0 `src/lib.rs` L99-102. SPKI uses the uncompressed point in 0.13.8 `src/public_key.rs` L482-484 and 0.14.3 L459-460. |
| PKCS#8 private key DER/PEM | unchanged | The inner ECPrivateKey has no parameters and does include the public key in both: 0.13.8 `src/secret_key/pkcs8.rs` L73 (via `to_sec1_der`, `parameters: None` at `src/secret_key.rs` L205) and 0.14.3 `src/secret_key/pkcs8.rs` L78-84. |
| **SEC1 private key DER/PEM** (`to_sec1_der`, `to_sec1_pem`, "EC PRIVATE KEY") | **changed**: now includes the curve OID | 0.14.3 `src/secret_key.rs` L296-303 sets `parameters: Some(NamedCurve(C::OID))`, versus `None` in 0.13.8. Both directions parse: 0.14.3 only checks the OID if present (L474-478), and 0.13.8 ignores it (`src/secret_key.rs` L352), so a rollback can read new files. CHANGELOG: "Include curve OID in SEC1 private keys (#1707, #1933)". |
| **RFC 6979 nonce when digest >= group order** | **changed** | ecdsa PR #777 "reduce z mod q when performing RFC6979. The RFC specifies this, however we were not performing it" (`https://github.com/RustCrypto/signatures/pull/777`); PR #1395 moved the reduction into rfc6979 0.6 (`https://github.com/RustCrypto/signatures/pull/1395`). 0.16.9 passed the raw digest (`src/hazmat.rs` L103-109), and rfc6979 0.4.0 documented that the caller must reduce (`src/lib.rs` L62). For P-256/SHA-256 this affects about 2^-32 of messages: a different but still valid deterministic signature. |

- For your sealed secrets: the seal format (scheme `chacha20poly1305-v1`, 12-byte nonce, ciphertext||tag, AAD bound) is unaffected.
- No changelog entry changes the ECDSA fixed-size r||s or DER signature encodings.

## 5. generic-array
- **Pin confirmed.**
  - crypto-common 0.1.7 (published 2025-11-12) declares `generic-array = { version = "=0.14.7", features = ["more_lengths"] }`: `https://docs.rs/crate/crypto-common/0.1.7/source/Cargo.toml.orig` L15 (normalized manifest `Cargo.toml` L53-55; crates.io dependency JSON `req: "=0.14.7"`).
  - 0.1.6 had `^0.14.4`.
  - It is the only exact pin among the old-stack dependents; aead 0.5.2, block-buffer 0.10.4, crypto-bigint 0.5.5, inout 0.1.4 use `^0.14`, elliptic-curve 0.13.8 `^0.14.6`, sec1 0.7.3 `^0.14.7` (index data).
  - The pin was deliberate: the crypto-common CHANGELOG says "Pin `generic-array` to v0.14.7 (#2088)" (`https://github.com/RustCrypto/traits/blob/master/crypto-common/CHANGELOG.md`). PR #2088 is "Workaround for #2036" (`https://github.com/RustCrypto/traits/pull/2088`).
  - Issue #2036, "generic-array 0.x deprecation warnings" (`https://github.com/RustCrypto/traits/issues/2036`), explains it: the maintainers' comment on 2025-11-12 says "crypto-common v0.1.7 with pinned generic-array is released!".
- **What 0.14.8 (2025-10-12) changed**, diffing the published tarballs:
  - `build.rs` L6-14 emits `cargo:warning=generic-array 0.14 is deprecated; please upgrade to generic-array 1.x` and sets `ga_is_deprecated` when rustc >= 1.65.
  - `src/lib.rs` L72-75 adds `#![cfg_attr(ga_is_deprecated, deprecated(note = "please upgrade to generic-array 1.x"))]`.
  - `doc_auto_cfg` became `doc_cfg`.
  - `impl_zeroize.rs` differs only by CRLF line endings.
  - Upstream commit: `https://github.com/fizyk20/generic-array/commit/d859e59b29412c8434563716e418884c6a9266b2`.
- **What 0.14.9 (2025-10-13) changed:** only `build.rs` L9-12, which emits `rustc-check-cfg` as `cargo:rustc-check-cfg` and only when rustc >= 1.80 ("Fix rustc-check-cfg emission", commit `02af3fea451ef810dd3bee78aa73ad46453b88a6`). The Cargo.toml diff is version-only. Neither release changed any runtime code or dependencies (`https://crates.io/api/v1/crates/generic-array/0.14.9/dependencies`). Both are un-yanked.
- **Consequence:** while any crate in the graph requires `=0.14.7`, Cargo cannot select 0.14.9, and there is no functional reason to want it. The correct fix is to drop the old stack, after which generic-array leaves the lock. Do not add your own `=0.14.7` pin.

## 6. Local impact (read-only observations; nothing was edited)
**This workspace** (`/home/gp/Projects/matter-rs-server`):
- `crates/rs-matter-ws-controller/Cargo.toml` L17-27 declares chacha20poly1305, getrandom, hkdf, hmac, p256, rand_core and sha2.
- Source greps (in `src`; the tests only mention chacha20poly1305 in comments) show only `sha2` and `getrandom::getrandom` are referenced. So chacha20poly1305, hkdf, hmac, p256 and rand_core look unused there: candidates to remove rather than upgrade.
- `sha2::{Digest, Sha256}` plus `hex::encode(digest)` and `&key_seed[..16]` compile unchanged on 0.11: `crates/rs-matter-ws-controller/src/session.rs` L10, L209-212; `src/thread_diag.rs` L11, L2459; `crates/rs-matter-ws-client/src/lib.rs` L15, L3998. `matter-rs-server` also uses sha2 (Cargo.toml L33).
- Two `getrandom::getrandom` call sites need `getrandom::fill`: `src/services.rs` L925 and `src/ota_upload.rs` L1133.

**Path dependency** `/home/gp/Projects/matter-rs/crates/rs-matter-controller` (outside this workspace but in this Cargo.lock; its `Cargo.toml` L22-34 has the same old pins):
- `src/seal.rs` L4-7, L291-295, L342-346: `Key::from_slice(&self.master_key)` and `Nonce::from_slice(..)` still compile but warn (deprecated, panicking). Replace with `Key::from(self.master_key)` and `Nonce::from(nonce_bytes)`. `encrypt`/`decrypt` with `Payload` are unchanged.
- `src/rs_matter.rs`:
  - L103 `use hmac::{Hmac, Mac}` needs `KeyInit` added for L363 `new_from_slice`.
  - L268 and L282 `verifying_key.to_encoded_point(false)` is a hard error; use `to_sec1_point(false)`.
  - L350 `Hkdf::<Sha256>::new(..).expand(..)`, L297-299 `sign`/`to_bytes`, L312-316 `from_sec1_bytes`/`from_slice`/`verify`, and L325-331 `Sha256::new/update/finalize` compile unchanged.
- `getrandom::getrandom` also appears at `src/seal.rs` L231, L240, L288; `src/rs_matter.rs` L263; `src/authority.rs` L433; `src/commissioning.rs` L1052; `src/controller.rs` L709, L716, L855; `src/domain.rs` L396; `src/ota.rs` L1653.
- rand_core is not referenced in either source tree (grep): drop it, or use `rand_core = "0.10"` with no features.
- Suggested manifest lines (not applied): `chacha20poly1305 = { version = "0.11", features = ["zeroize"] }`, `getrandom = "0.4"`, `hkdf = "0.13"`, `hmac = "0.13"`, `p256 = { version = "0.14", features = ["ecdsa", "arithmetic", "pem"] }`, `sha2 = "0.11"`. Note that `precomputed-tables` is now in p256's default features.

## 7. Gaps and uncertainties
- No compilation was performed, so all API claims come from reading sources. The `AeadInPlace`/`AeadInOut` ambiguity, the failure modes of mixed version sets, and the missing `{:x}` formatting (derived from the absence of any `LowerHex` impl in the sources) are inferences.
- The resolver is my re-implementation, validated against your lock for the old stack. Real Cargo could differ slightly if other workspace crates constrain shared crates such as libc, zeroize or cfg-if.
- I did not run cargo-audit; the advisory conclusions come from reading advisory-db files.
- Not examined: the sibling workspace's own Cargo.lock, DER signature parsing strictness in ecdsa beyond the der changelog, and rand 0.10's `SysRng` source (cited from its CHANGELOG only).
