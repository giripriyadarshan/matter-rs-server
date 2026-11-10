# base64 0.23 and reqwest 0.13 Upgrade Research (matter-rs-server)

On 2026-11-10, this report was produced by a read-only research subagent from primary sources and returned inline (the agent could not write files); the Chief of Staff persisted it verbatim below.

## Summary

- **MSRV:** compatible with Rust 1.92.
  - base64 0.23.1 is final (2026-08-04), rust-version 1.71.0, edition 2021.
  - reqwest 0.13.5 is final (2026-09-08), rust-version 1.85.0, edition 2021. It was raised from 1.64 in 0.13.4.
  - The highest declared MSRV among about 75 transitive crates is 1.88 (icu_normalizer, icu_properties, encoding_rs). hyper-util 0.1.21, hyper-rustls, rustls-platform-verifier and tokio 1.54 are 1.85.
- **reqwest features:** `reqwest = { version = "0.13", default-features = false, features = ["json", "stream", "rustls"] }`. `rustls-tls` no longer exists (renamed `rustls`). `json` and `stream` remain. `query` and `form` are now opt-in.
- **TLS defaults:**
  - The crypto provider is now aws-lc-rs (was ring).
  - The verifier is rustls-platform-verifier, which uses the system CA store on Linux (bundled webpki-roots is gone).
  - No explicit provider install is needed with `rustls`.
  - To keep ring, use `rustls-no-provider` plus your own rustls/ring and `install_default()`.
- **Build environment (Linux):**
  - Only a C/C++ compiler is needed, and ring already needs a C toolchain today. No CMake, NASM, clang, bindgen or Go.
  - With no system CA bundle, `ClientBuilder::build()` now errors and `Client::new()` panics, even for plain http://.
  - Each build re-reads the system roots, so build one `Client` and reuse it.
  - Upstream publishes no binary-size numbers; I estimate about +6 crates on the Linux graph.
- **base64 output compatibility:** unchanged for STANDARD, STANDARD_NO_PAD, URL_SAFE and URL_SAFE_NO_PAD. Encoded output and decode accept/reject are identical; only error shape and formatting differ. This is a source-diff review, not a differential run.
- **Top breaking changes:**
  - base64: `DecodeError::InvalidLastSymbol` is now a struct variant. `Engine` gains a required `padding()`. `DecodeError` Debug now prints the Display text. The default `simd-unsafe` feature (unsafe code) cannot be disabled while reqwest 0.13.5 or hyper-util 0.1.21 is in the graph.
  - reqwest: the `rustls-tls*` features, `tls_built_in_*`, `trust_dns` and `dns_resolver2` are removed. `query()` and `form()` need features. Body and JSON decode errors now include the URL (0.13.4 and later).
- **Interop:** no reqwest or base64 type crosses a public API here, so no upgrade is forced in lockstep. The sibling crate `rs-matter-controller` also pins reqwest 0.12 and base64 0.22, so upgrade it together or two TLS stacks (ring and aws-lc) get built.

## Full report

### 0. Method

- Sources: crates.io API JSON, upstream GitHub tags, compare views, CHANGELOGs and release notes, docs.rs, and upstream docs for aws-lc-rs, rustls and rustls-platform-verifier. Data is as of 2026-11-10.
- Nothing was compiled and Cargo was never run. Verification is by reading sources and metadata.

### 1. Release status, MSRV and edition

**base64**

| version | status | published (crates.io) | rust-version | edition | default features |
|---|---|---|---|---|---|
| 0.23.1 | final, not yanked | 2026-08-04T12:34:31Z | 1.71.0 | 2021 | std, simd-unsafe |
| 0.23.0 | final | 2026-07-23T13:57:30Z | 1.71.0 | 2021 | std, simd-unsafe |
| 0.22.1 | final | 2024-04-30T23:16:40Z | 1.48.0 | 2018 | std |

- Sources: https://crates.io/api/v1/crates/base64, https://crates.io/api/v1/crates/base64/0.23.1, https://crates.io/api/v1/crates/base64/0.22.1
- 0.23.1 is the newest release (`max_version` and `max_stable_version`).
- Cargo.toml: edition 2021, `rust-version = "1.71.0"` with the comment "dev-dependencies require newer toolchains, but the main code doesn't". Features: `default = ["std", "simd-unsafe"]`. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/Cargo.toml#L12-L14 and https://github.com/marshallpierce/rust-base64/blob/v0.23.1/Cargo.toml#L46-L52
- There are no runtime dependencies, only dev-dependencies. https://crates.io/api/v1/crates/base64/0.23.1/dependencies
- The docs.rs build succeeded. https://docs.rs/crate/base64/0.23.1/status.json

**reqwest**

| version | status | published | rust-version | edition |
|---|---|---|---|---|
| 0.13.5 | final (GitHub release `prerelease` is false), newest on crates.io | 2026-09-08T20:55:26Z | 1.85.0 | 2021 |
| 0.13.4 | final | 2026-05-25 | 1.85.0 | 2021 |
| 0.13.0 | final | 2025-12-30, after 0.13.0-rc.1 on 2025-12-23 | 1.64.0 | 2021 |
| 0.12.28 | final (current) | 2025-12-22 | 1.64.0 | 2021 |

- Sources: https://crates.io/api/v1/crates/reqwest, https://crates.io/api/v1/crates/reqwest/0.13.5, https://github.com/seanmonstar/reqwest/releases/tag/v0.13.5
- Cargo.toml for 0.13.5 declares edition 2021 and `rust-version = "1.85.0"`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L12-L13
- The MSRV moved from 1.64 to 1.85 in 0.13.4 via commit "chore: upgrade MSRV to 1.85 (#3038)". The CHANGELOG does not mention it. https://github.com/seanmonstar/reqwest/commit/17a7dc5a89 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/CHANGELOG.md#L9-L16
- The docs.rs build succeeded. https://docs.rs/crate/reqwest/0.13.5/status.json
- Unreleased commits exist on master after v0.13.5 (tower-http 0.7, a `base64` default-features fix). They are not in 0.13.5. https://github.com/seanmonstar/reqwest/commit/a7abe639ae

**Transitive crates**

Each row is the newest version satisfying reqwest 0.13.5's requirement. URL pattern for every row: `https://crates.io/api/v1/crates/<crate>` (field `versions[].rust_version`). The dependency requirements come from https://crates.io/api/v1/crates/reqwest/0.13.5/dependencies.

| crate | newest matching | rust-version |
|---|---|---|
| hyper | 1.12.0 | 1.63 |
| hyper-util | 0.1.21 (edition 2024) | 1.85 |
| http | 1.5.0 | 1.57.0 |
| http-body, http-body-util | 1.1.0 and 0.1.5 | 1.61 |
| tower | 0.5.3 | 1.64.0 |
| tower-http | 0.6.11 | 1.64 |
| tower-service | 0.3.3 | none declared |
| h2 (only with `http2`) | 0.4.20 | 1.63 |
| url | 2.5.8 | 1.63 |
| idna | 1.1.0 | 1.57 |
| idna_adapter | 1.2.2 | 1.86 |
| icu_normalizer, icu_properties | 2.4.0 | 1.88 |
| rustls | 0.23.46 | 1.71 |
| tokio-rustls | 0.26.6 | 1.71 |
| hyper-rustls | 0.27.10 | 1.85 |
| rustls-platform-verifier | 0.7.1 | 1.85 |
| rustls-native-certs | 0.8.5 | 1.71 |
| openssl-probe | 0.2.2 | 1.60.0 |
| rustls-webpki | 0.103.16 | 1.71 |
| aws-lc-rs (new default provider) | 1.19.0 | 1.71.0 |
| aws-lc-sys | 0.47.0 | 1.71.0 |
| ring (0.12 provider) | 0.17.14 | 1.66.0 |
| webpki-roots (0.12 bundled roots) | 1.0.11 | 1.71 |
| tokio | 1.54.1 | 1.85 |
| tokio-util | 0.7.20 | 1.85 |
| futures-util | 0.3.34 | 1.71 |
| serde_json | 1.0.154 | 1.71 |
| base64 | 0.23.1 | 1.71.0 |
| encoding_rs (only with `charset`) | 0.8.44 | 1.88 |
| cc, cmake (aws-lc-sys build deps) | 1.11.1 and 0.1.58 | 1.65 |

- The url chain is confirmed: url 2.5.8 depends on idna 1.1.0, then idna_adapter 1.2.2, then icu_normalizer and icu_properties 2.x. https://crates.io/api/v1/crates/url/2.5.8/dependencies, https://crates.io/api/v1/crates/idna/1.1.0/dependencies, https://crates.io/api/v1/crates/idna_adapter/1.2.2/dependencies
- **Verdict:** every crate I checked declares rust-version at most 1.88. The workspace uses resolver 3 and rust-version 1.92, so Cargo's `incompatible-rust-versions` defaults to `fallback`. It prefers versions whose rust-version is at most 1.92. https://doc.rust-lang.org/cargo/reference/resolver.html#resolver-versions and https://doc.rust-lang.org/cargo/reference/resolver.html#rust-version
- A dependency's own edition (hyper-util is 2024, reqwest is 2021) does not need to match the workspace edition.
- Your `cargo update --dry-run` showing no "requires Rust" note is consistent with this.
- The existing `Cargo.lock` already holds the newest versions of the non-TLS crates in the table: hyper 1.12.0, hyper-util 0.1.21, http 1.5.0, tower 0.5.3, tower-http 0.6.11, rustls 0.23.46, tokio 1.54.1, url 2.5.8, idna 1.1.0 (`/home/gp/Projects/matter-rs-server/Cargo.lock`, read-only scan). Only the aws-lc, platform-verifier and native-certs crates would be new.

### 2. base64 0.22.1 to 0.23.1

Source of truth is the tag diff: https://github.com/marshallpierce/rust-base64/compare/v0.22.1...v0.23.1 (39 commits, 31 files).

**2.1 Upstream release notes**

The notes are at https://github.com/marshallpierce/rust-base64/blob/v0.23.1/RELEASE-NOTES.md#L1-L14.

- 0.23.1: the tests build again on non-SIMD architectures.
- 0.23.0:
  - more consts for preconfigured configs and engines;
  - `DecodeError::InvalidLastSymbol` is made clearer by including the decoded value;
  - SIMD engines (`Simd`, `Avx2`, `Neon`) behind a default-on `simd-unsafe` feature;
  - MSRV 1.71.0;
  - custom padding symbols.
- The notes do not label anything as breaking, but the diff shows the compile-time breaks below.

**2.2 Compile-time breaking changes**

- `DecodeError::InvalidLastSymbol(usize, u8)` became `InvalidLastSymbol { offset: usize, symbol: u8, symbol_value: u8 }`. `DecodeError` is not `#[non_exhaustive]`, so matching the old tuple form stops compiling.
  - Before: https://github.com/marshallpierce/rust-base64/blob/v0.22.1/src/decode.rs#L26
  - After: https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/decode.rs#L29
  - Docs: https://docs.rs/base64/0.23.1/base64/enum.DecodeError.html
- `Engine` gained a required method `fn padding(&self) -> Symbol;`. This only affects hand-written `Engine` implementors; `GeneralPurpose` implements it. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/engine/mod.rs#L456 and https://docs.rs/base64/0.23.1/base64/engine/trait.Engine.html
- `Alphabet` gained a hidden `padding` field and new API: `Alphabet::new_with_padding`, `symbols()`, `padding()`, and a public `alphabet::Symbol` type. `Alphabet::new(&str)` keeps its signature. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/alphabet.rs#L84-L99 and https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/alphabet.rs#L142-L152
- MSRV went from 1.48 to 1.71 and the edition from 2018 to 2021. There is a new default feature, `simd-unsafe` (see 2.6). https://github.com/marshallpierce/rust-base64/blob/v0.23.1/Cargo.toml#L12-L14

**2.3 Runtime-visible changes**

- `DecodeError`'s `Debug` is now hand-written and delegates to `Display`, so `{:?}`, `unwrap()` and `expect()` output changes for every variant. 0.22.1 derived Debug (decode.rs#L9); 0.23.1 uses `write!(f, "{}", self)`. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/decode.rs#L79-L83
- `Display` changes only for `InvalidLastSymbol`:
  - old: `Invalid last symbol {byte}, offset {index}.` (https://github.com/marshallpierce/rust-base64/blob/v0.22.1/src/decode.rs#L40)
  - new: `Invalid last symbol 0x57 ('W') at offset 100, decoded as 0b00010110.` (https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/decode.rs#L60, test at #L326-L335)
- Display for `InvalidByte`, `InvalidLength` and `InvalidPadding` is unchanged (see the decode.rs patch in the compare view above).
- `Alphabet`'s Debug is now manual and prints `Alphabet { symbols: "...", padding: '=' }`. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/alphabet.rs#L155-L170
- `#[must_use]` was added to `encoded_len` and `decoded_len_estimate`. `GeneralPurposeConfig::new` and the `with_*` builders got it too. This only produces warnings if the results are ignored. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/encode.rs#L100-L101

**2.4 Unchanged APIs your code uses**

- Engine methods: `Engine::encode`, `decode`, `decode_vec`, `decode_slice`.
- Presets: `general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD, PAD, NO_PAD}`.
- `prelude::BASE64_*` still alias those same scalar presets. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/prelude.rs#L17-L22
- `encoded_len(bytes_len: usize, padding: bool) -> Option<usize>`.
- `display::Base64Display` is not in the 31-file diff.
- The `read` and `write` helpers had internal edits only.
- Additive: `*_PAD_INDIFFERENT` and `*_NO_PAD_INDIFFERENT` consts (https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/engine/general_purpose/mod.rs#L442-L506), the `engine::Scalar` alias (L39 of the same file), and the `Simd`, `Avx2`, `Neon` engines (https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/engine/mod.rs#L43-L55).

**2.5 Does output or decode acceptance change? Verdict: no, for the four presets.**

- The preset configs are identical in both tags. `GeneralPurposeConfig::new()` is `{ encode_padding: true, decode_allow_trailing_bits: false, decode_padding_mode: RequireCanonical }`.
  - 0.22.1: https://github.com/marshallpierce/rust-base64/blob/v0.22.1/src/engine/general_purpose/mod.rs#L257-L264
  - 0.23.1: https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/engine/general_purpose/mod.rs#L337-L344
- STANDARD and URL_SAFE use `PAD`; the `*_NO_PAD` presets use `NO_PAD` (padding off, `RequireNone`). https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/engine/general_purpose/mod.rs#L436-L472 and https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/engine/general_purpose/mod.rs#L487-L505
- The trailing-bits check is unchanged: `!decode_allow_trailing_bits && (leftover_num & mask) != 0` returns `InvalidLastSymbol`. The diff only changes the error shape and takes the padding symbol as a parameter. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/engine/general_purpose/decode_suffix.rs#L140-L147
- Commit "Document no trailing trailing bits" is documentation only. The prelude now says "All of these engine presets enforce no trailing bits when decoding". https://github.com/marshallpierce/rust-base64/commit/fbec5f1050 and https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/prelude.rs#L6
- The encode path was refactored into `encode_helper` and `encode_scalar_tail` with identical table lookups. The padding byte is `=` for every built-in alphabet. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/alphabet.rs#L11 and https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/encode.rs#L136
- Test expectations in `src/engine/tests.rs` changed only in the shape of `InvalidLastSymbol`. The SIMD engines are added to the same `all_engines` conformance template. See the compare view for `src/engine/tests.rs`: https://github.com/marshallpierce/rust-base64/compare/v0.22.1...v0.23.1
- The presets remain the scalar `GeneralPurpose` type. The SIMD engines are separate opt-in constructors, so default-on `simd-unsafe` does not change what `BASE64_STANDARD` does.
- Behavior that stays the same in both versions:
  - canonical padding is required for the padded presets and forbidden for the `NO_PAD` presets;
  - non-zero trailing bits are rejected;
  - whitespace and newlines are rejected as `InvalidByte`.
- Caveat: this verdict is from reading the diff and upstream tests, not from running both versions on the same inputs.

**2.6 `simd-unsafe` and feature unification**

- It is the only feature that introduces `unsafe`. Without it the crate is `#![forbid(unsafe_code)]`; with it, `deny(unsafe_code)`. https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/lib.rs#L248-L266 and https://github.com/marshallpierce/rust-base64/blob/v0.23.1/src/lib.rs#L281-L285
- reqwest 0.13.5 declares `base64 = "0.23"` with default features. https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L98
- hyper-util 0.1.21 declares `base64 ^0.23` as an optional dependency with default features, enabled by `client-proxy`, which reqwest uses. https://crates.io/api/v1/crates/hyper-util/0.1.21/dependencies
- Cargo unifies features, so `default-features = false` on your own base64 dependency cannot remove `simd-unsafe` while either is in the graph.
- Upstream acknowledged this: https://github.com/seanmonstar/reqwest/issues/3099, fixed on master (not in 0.13.5) by https://github.com/seanmonstar/reqwest/commit/a7abe639ae. hyper-util would still enable defaults.
- Your workspace `unsafe_code = "forbid"` lint covers only workspace crates.
- The SIMD code is inert unless `Simd`, `Avx2` or `Neon` is constructed.
- `Cargo.lock` already resolves `base64 0.23.1` through hyper-util 0.1.21 (`/home/gp/Projects/matter-rs-server/Cargo.lock:43-47` and `:507-:514`), so this unsafe-capable crate is already in today's graph.

### 3. reqwest 0.12.28 to 0.13.5

The overall diff is https://github.com/seanmonstar/reqwest/compare/v0.12.28...v0.13.5 (72 commits). The 0.13.0 breaking-change list is at https://github.com/seanmonstar/reqwest/blob/v0.13.5/CHANGELOG.md#L39-L51, and the same text is in https://github.com/seanmonstar/reqwest/releases/tag/v0.13.0.

**3.1 Cargo features**

- Defaults in 0.13.5: `default = ["default-tls", "charset", "http2", "system-proxy"]` and `default-tls = ["rustls"]`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L39-L41 and https://docs.rs/crate/reqwest/0.13.5/features
- In 0.12.28, `default-tls` was native-tls, which means OpenSSL on Linux. https://crates.io/api/v1/crates/reqwest/0.12.28 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/tls.rs#L30-L33
- Removed or renamed:
  - `rustls-tls` is now `rustls` (CHANGELOG#L44).
  - `rustls-tls-webpki-roots`, `-native-roots`, `-manual-roots` and `-no-provider` are removed. `rustls-no-provider` is the replacement (CHANGELOG#L45-L46; commit https://github.com/seanmonstar/reqwest/commit/934bc84bd8).
  - `native-tls-alpn` is gone; ALPN is now on by default and `native-tls-no-alpn` opts out (CHANGELOG#L47).
  - `trust-dns` and `macos-system-configuration` are removed (https://github.com/seanmonstar/reqwest/commit/19ca5d476f).
  - `rustls-tls` does not appear in the 0.13.5 feature table, so a manifest that still lists it cannot resolve. https://crates.io/api/v1/crates/reqwest/0.13.5
- `query` and `form` are new opt-in features. In 0.12 `serde` and `serde_urlencoded` were mandatory dependencies. `RequestBuilder::query()` and `form()` are now gated on them. https://github.com/seanmonstar/reqwest/commit/9fa9067f34 and https://crates.io/api/v1/crates/reqwest/0.12.28/dependencies
- Still present:
  - `json = ["dep:serde", "dep:serde_json"]`
  - `stream = ["tokio/fs", "dep:futures-util", "dep:tokio-util", "dep:wasm-streams"]` (the last is wasm-only)
  - https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L66 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L72
- With `default-features = false`, `default-tls` is off, so you must list `rustls` explicitly. The docs warn that `default-tls` is enabled if any other crate enables reqwest defaults. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/tls.rs#L19-L28

**3.2 TLS backend, provider and roots**

- Default backend is rustls. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/tls.rs#L621-L636
- `rustls` enables aws-lc-rs on rustls, tokio-rustls and hyper-rustls plus rustls-platform-verifier. https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L45 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L91
- In 0.12.28, `rustls-tls` meant the bundled `webpki-roots` crate plus ring. https://crates.io/api/v1/crates/reqwest/0.12.28, https://github.com/seanmonstar/reqwest/blob/v0.12.28/src/async_impl/client.rs#L692-L695 and https://github.com/seanmonstar/reqwest/blob/v0.12.28/src/async_impl/client.rs#L761-L771
- Does a provider need explicit installation?
  - Not with `rustls`. reqwest uses `CryptoProvider::get_default()` if one is installed, otherwise aws-lc-rs, and then calls `builder_with_provider`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L719-L729 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L2498-L2511
  - Yes with `rustls-no-provider`. Client construction panics if no provider is installed. Install one first, for example `rustls::crypto::ring::default_provider().install_default()`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/tls.rs#L46-L66
- Verification and root store:
  - The default is rustls-platform-verifier, unless `tls_certs_only(...)` was called. `tls_certs_merge(...)` goes through `Verifier::new_with_extra_roots`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L750-L785 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L1856-L1906
  - On Linux this means the system CA bundle, found via rustls-native-certs and openssl-probe, verified by webpki, with no revocation support. https://github.com/rustls/rustls-platform-verifier/blob/v/0.7.1/README.md#L26 and https://github.com/rustls/rustls-platform-verifier/blob/v/0.7.1/README.md#L39-L41
  - `SSL_CERT_FILE` and `SSL_CERT_DIR` are honoured. https://github.com/rustls/rustls-native-certs/blob/main/README.md#L42-L55
- **Behavior change to plan for:**
  - On Linux, `Verifier::new` loads native roots at construction. It returns `Err("No CA certificates were loaded from the system")` if the store is empty. https://github.com/rustls/rustls-platform-verifier/blob/v/0.7.1/rustls-platform-verifier/src/verification/others.rs#L85-L111
  - reqwest calls it inside `ClientBuilder::build()` for the default backend, before any URL is known, so `build()` can fail even for http:// use. `Client::new()` panics on failure. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L409 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L2516-L2525
  - Each verifier re-reads the roots by design (https://github.com/rustls/rustls-platform-verifier/blob/v/0.7.1/rustls-platform-verifier/src/verification/others.rs#L14-L21). rustls-native-certs calls loading its ~300KB bundle "expensive" and says to call it sparingly. https://github.com/rustls/rustls-native-certs/blob/main/README.md#L34-L36 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/lib.rs#L52-L54

**3.3 Client and ClientBuilder**

- Unchanged signatures and defaults: `timeout`, `connect_timeout`, `read_timeout`, `redirect`, `proxy`, `no_proxy`, `pool_*`, `tcp_*`, `https_only`, `user_agent`, `default_headers`.
- Default values are identical in both versions: connect, total and read timeouts none; pool idle 90s; tcp keepalive 15s; tcp user timeout 30s; HTTP version preference All. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L300-L333 and https://github.com/seanmonstar/reqwest/blob/v0.12.28/src/async_impl/client.rs#L299-L336
- Removed:
  - `tls_built_in_root_certs`, `tls_built_in_webpki_certs`, `tls_built_in_native_certs` (https://github.com/seanmonstar/reqwest/blob/v0.12.28/src/async_impl/client.rs#L1914-L1945)
  - `trust_dns` and `no_trust_dns`, and `RequestBuilder::fetch_mode_no_cors` on non-wasm (https://github.com/seanmonstar/reqwest/commit/8623817abc)
  - `dns_resolver2` is folded into `dns_resolver<R>(resolver: R)`; the old form took `Arc<R>` (https://github.com/seanmonstar/reqwest/commit/421c3da083)
- Added: `tls_certs_merge`, `tls_certs_only`, `tls_crls_only`, `tls_backend_rustls`, `tls_backend_native`, `tls_backend_preconfigured`, `tls_version_min`, `tls_version_max`, `tls_danger_accept_invalid_certs`, `tls_danger_accept_invalid_hostnames`, `tls_sslkeylogfile` (0.13.4), `http1_max_headers` (0.13.5). The old names (`use_rustls_tls`, `add_root_certificate`, `danger_accept_invalid_certs`, `min_tls_version` and others) still compile, with "soft" deprecation and no warnings. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L1877-L2209 and CHANGELOG#L50-L51.
- `webpki-roots` TrustAnchors cannot be passed to `tls_certs_only`. `Certificate` only has `from_der` and `from_pem`, and `from_trust_anchor` is a commented-out stub. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/tls.rs#L150-L231

**3.4 Request, Response and Error**

- `Response::json`, `text`, `bytes`, `chunk`, `bytes_stream` (needs `stream`), `error_for_status` and `error_for_status_ref` keep their signatures. `bytes_stream` still returns `impl Stream<Item = Result<Bytes>>`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/response.rs#L269-L273, #L351-L353 and #L378-L386
- Since 0.13.4, `json()` and `bytes()` decode errors carry the request URL. This is not in the CHANGELOG. `Display` therefore ends with ` for url (...)`. 0.12.28 has no such wrapper. https://github.com/seanmonstar/reqwest/commit/c86f860395, https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/response.rs#L430-L437 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/error.rs#L300-L302
- `Error`'s public methods are unchanged. `is_dns()` was added, and DNS failures now carry a `DnsError` wrapper in the source chain. `is_timeout()` also sees timeouts wrapped in decode errors. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/error.rs#L176-L186
- `RequestBuilder::json()` behavior is the same on non-wasm.

**3.5 HTTP/2, HTTP/3, proxies and redirects**

- `http2` is a default feature in both versions. Under `default-features = false` it is off in both, and ALPN is `http/1.1` only. Nothing changes unless you add `http2`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml#L43 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L825-L844
- HTTP/3 is unstable. It needs the `http3` feature and `RUSTFLAGS="--cfg reqwest_unstable"`. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/lib.rs#L219-L234 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/lib.rs#L252-L258
- Environment proxies (`HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`) stay on by default. `system-proxy` only adds macOS and Windows OS settings. 0.13.5 fixes wrong proxy credentials when several proxies match. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/lib.rs#L142-L156 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/CHANGELOG.md#L7
- The default redirect policy is unchanged. Since 0.13.4, Authorization and Cookie headers are also stripped when a redirect changes scheme. https://github.com/seanmonstar/reqwest/commit/03db63a48f

**3.6 Feature recipes**

- **A (recommended):** `features = ["json", "stream", "rustls"]` with `default-features = false`.
- **B (keep ring):** `features = ["json", "stream", "rustls-no-provider"]` plus `rustls = { version = "0.23", default-features = false, features = ["ring", "std", "tls12"] }`, with `install_default()` called before any `Client` is built (documented at https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/tls.rs#L46-L62). The platform verifier is still compiled. The exact feature set for the direct rustls dependency is my inference from the feature tables.
- **C (keep Mozilla roots, container-friendly):** add `webpki-root-certs` (1.0.11, rust-version 1.71, https://crates.io/api/v1/crates/webpki-root-certs) and pass its roots through `reqwest::Certificate::from_der` into `.tls_certs_only(...)`. Use `.tls_certs_merge(...)` to keep system roots as well; that also avoids the empty-store build failure. The constant is `&[CertificateDer<'static>]` (https://docs.rs/webpki-root-certs/1.0.11/webpki_root_certs/constant.TLS_SERVER_ROOT_CERTS.html). The components are verified; the combination is my inference.
- **D (HTTP-only):** `features = ["json", "stream"]` compiles no TLS backend. This only helps if every crate in the final binary drops TLS, because features unify across the graph.

### 4. Build environment on Linux

- aws-lc-sys (non-FIPS) default needs only a C/C++ compiler. CMake, bindgen and Go are never required. https://aws.github.io/aws-lc-rs/requirements/index.html and https://aws.github.io/aws-lc-rs/requirements/linux.html
- Its default build uses the `cc` crate builder: "CMake is not required for `aws-lc-sys`". The library is built static by default. https://aws.github.io/aws-lc-rs/resources.html
- NASM is needed only for Windows x86 and x86-64, with prebuilt objects as a fallback. https://github.com/aws/aws-lc-rs/blob/main/aws-lc-sys/README.md#L64-L80
- Pre-generated bindings exist for Linux gnu and musl on x86_64, aarch64 and i686, and "universal" bindings cover all supported platforms. Supported Linux targets include `armv7-unknown-linux-gnueabihf`, `aarch64-*` and `riscv64gc`. https://github.com/aws/aws-lc-rs/blob/main/aws-lc-sys/README.md#L50-L62 and https://aws.github.io/aws-lc-rs/platform_support.html
- aws-lc-sys 0.47.0 still has build crates `cmake`, `dunce`, `fs_extra`, `pkg-config` and `cc`, which compile but do not invoke a CMake binary by default. https://crates.io/api/v1/crates/aws-lc-sys/0.47.0/dependencies
- ring (what you build today) "requires a C (but not C++) toolchain", and Perl is not needed for crates.io builds. So the baseline requirement of a C compiler does not change. https://github.com/briansmith/ring/blob/main/BUILDING.md#L7 and https://github.com/briansmith/ring/blob/main/BUILDING.md#L32-L36
- rustls-platform-verifier on Linux is pure Rust (rustls-native-certs, openssl-probe, rustls-webpki). There is no OpenSSL link. https://crates.io/api/v1/crates/rustls-platform-verifier/0.7.1/dependencies and https://crates.io/api/v1/crates/rustls-native-certs/0.8.5/dependencies
- Runtime requirement: a CA bundle (for example Debian `ca-certificates`) or `SSL_CERT_FILE` / `SSL_CERT_DIR`. See 3.2 for the failure mode.
- Binary size and compile time: I found no upstream figures. The issue and PR discussions (https://github.com/seanmonstar/reqwest/issues/2723, https://github.com/seanmonstar/reqwest/pull/2752) give none. Published source tarball sizes are the only proxy (not binary size): aws-lc-sys 9,737,619 B, ring 1,502,610 B, aws-lc-rs 256,251 B, webpki-roots 214,596 B, rustls-platform-verifier 60,698 B, rustls-native-certs 21,110 B (crates.io `crate_size`).
- Crate-set delta on the Linux build graph, estimated from the feature tables and the local lock (not computed with Cargo):
  - removed: ring, webpki-roots, serde_urlencoded (unless `query` or `form` is enabled);
  - added: aws-lc-rs, aws-lc-sys, rustls-platform-verifier, rustls-native-certs, openssl-probe, cmake, dunce, fs_extra, pkg-config (absent from your lock today);
  - net about +6.
- `Cargo.lock` lists all targets, so it will grow more than the Linux graph does (platform-verifier pulls in Apple, Windows and Android crates).

### 5. Interoperability

- reqwest types (`Client`, `ClientBuilder`, `Request`, `RequestBuilder`, `Response`, `Error`, `Body`, `Certificate`, `Identity`, `Proxy`) are distinct per reqwest major. Cargo allows 0.12 and 0.13 side by side, but a public API that takes or returns these types forces the library and its consumer onto the same series.
- `http::{header, Method, StatusCode, Version}` and `url::Url` are re-exported (https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/lib.rs#L279-L282). Both 0.12.28 and 0.13.5 require http ^1.1, url ^2.4, bytes ^1.2 and hyper ^1.1, so those types interoperate across the two reqwest majors. https://crates.io/api/v1/crates/reqwest/0.12.28/dependencies and https://crates.io/api/v1/crates/reqwest/0.13.5/dependencies
- `tls_backend_preconfigured(impl Any)` expects a `rustls::ClientConfig` from the same rustls 0.23 line as reqwest's. https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L2209
- Mixed 0.12 and 0.13 in one binary:
  - Both compile. Cargo builds one rustls 0.23.x with both ring and aws-lc-rs enabled.
  - Each reqwest picks its provider explicitly and prefers a process-default provider if one is installed. https://github.com/seanmonstar/reqwest/blob/v0.12.28/src/async_impl/client.rs#L761-L776 and https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs#L719-L729
  - You get two HTTP/TLS stacks and both crypto libraries.
  - Other code that relies on `ClientConfig::builder()` would depend on rustls' default-selection rules. https://docs.rs/rustls/0.23.46/rustls/crypto/struct.CryptoProvider.html
- base64:
  - It is not part of reqwest's public API; it is used only by `util.rs::basic_auth`. https://github.com/seanmonstar/reqwest/issues/3099
  - `DecodeError`, `Engine` and `Alphabet` differ between 0.22 and 0.23, so a public API exposing them would force lockstep.
  - reqwest 0.13.5 and hyper-util 0.1.21 depend on base64 ^0.23, while 0.12.28 depends on ^0.22. https://crates.io/api/v1/crates/reqwest/0.13.5/dependencies and https://crates.io/api/v1/crates/hyper-util/0.1.21/dependencies

### 6. Local observations (read-only)

- Manifests:
  - `base64 = "0.22"` is in `/home/gp/Projects/matter-rs-server/crates/matter-rs-server/Cargo.toml:28`, `/home/gp/Projects/matter-rs-server/crates/rs-matter-ws-client/Cargo.toml:13` and `/home/gp/Projects/matter-rs-server/crates/rs-matter-ws-controller/Cargo.toml:15`.
  - `reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls", "stream"] }` is in `/home/gp/Projects/matter-rs-server/crates/rs-matter-ws-controller/Cargo.toml:24` and in `/home/gp/Projects/matter-rs/crates/rs-matter-controller/Cargo.toml:30`.
  - `rs-matter-controller` also has `base64 = "0.22"` at `Cargo.toml:20`.
- Lockfile: `base64 0.22.1` is used by the three workspace crates, rs-matter-controller and reqwest 0.12.28; `base64 0.23.1` by hyper-util 0.1.21 (`Cargo.lock:37-47` and `:507-:514`). Moving all five to 0.23 leaves one copy.
- Public API: `rs-matter-controller` keeps `reqwest::Client` in a private field of `ReqwestDclTransport` behind the reqwest-agnostic `DclHttpTransport` trait. No reqwest type is in a public signature. `/home/gp/Projects/matter-rs/crates/rs-matter-controller/src/dcl.rs:306-321`
- Client creation: `ReqwestDclTransport::default()` falls back to `Client::new()` on error, which panics under 0.13 if no CA bundle is found. `/home/gp/Projects/matter-rs/crates/rs-matter-controller/src/dcl.rs:312-321`
- OTBR calls: they use `http://` URLs and build a fresh `Client` per call. `probe_otbr_rest` uses `.build().ok()?`, so a CA-store failure would silently look like "not an OTBR". `/home/gp/Projects/matter-rs-server/crates/rs-matter-ws-controller/src/thread_diag.rs:861-867`, `:890`, `:955-959` and `:1529-1533`
- reqwest API surface used: `Client::builder().timeout().build()`, `.get().header().send()`, `.status()`, `.json()` and `.text()`. No `query()`, `form()`, `bytes_stream()`, `chunk()` or `error_for_status` call was found in the workspace or sibling `src`. All used signatures are unchanged.
- base64 use: `Engine::encode` and `decode` only, with `{e}` Display formatting. No `DecodeError` variant is matched, and no "Invalid last symbol" or other base64 error text appears in code or tests (grep). `/home/gp/Projects/matter-rs-server/crates/rs-matter-ws-controller/src/codec.rs:1920-1929` tries STANDARD, STANDARD_NO_PAD, URL_SAFE and URL_SAFE_NO_PAD in order, which is unaffected.
- Lints: the workspace denies `unwrap_used`, `expect_used` and `let_underscore_must_use`. Handle the `Result` of `install_default()` explicitly if you take recipe B. `/home/gp/Projects/matter-rs-server/Cargo.toml:16-24`

### 7. Gaps and uncertainties

- Nothing was compiled or run. The base64 compatibility verdict is from reading the diff and upstream tests, with no differential run. I did not analyze the streaming `DecoderReader`, which is unused here.
- Binary-size and compile-time deltas are unavailable from upstream. The crate-count delta is an estimate, not a `cargo tree` result.
- Recipe C is my inference from verified parts. Recipe B's exact rustls feature set is derived from feature tables and the documented example.
- I cannot tell whether reqwest 0.13.6 will ship the `base64` default-features fix; it is on master only. hyper-util 0.1.21 would still enable base64 defaults.
- `Cargo.lock` carries `quinn*` entries for reqwest 0.12.28 even though `http3` is not enabled. I did not investigate why.
- I did not review reqwest's blocking, cookies, multipart, hickory-dns or http3 changes (unused here).
