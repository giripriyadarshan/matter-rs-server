# Deployment Notes

Build and runtime requirements of the Matter Server (the `matter-server` binary) for container image packagers and operators. On 2026-11-10 this page holds the TLS requirements decided in [ADR-0005](adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md): what Phase 1 (in force from 2026-11-10, with no dependency version changes) requires, and what Phase 2 (the shared dependency bump, which waits for upstream `rs-matter-controller` and had not started on 2026-11-10) will change.

## Build Requirements of the TLS Crypto Provider

The Matter Server compiles exactly one rustls crypto provider, and that provider's C sources set the native build requirements.

| Phase | Provider | Needs on Linux | Does not need on Linux |
| --- | --- | --- | --- |
| Phase 1 (from 2026-11-10, `reqwest` 0.12) | `ring` | a C compiler | a C++ compiler or Perl |
| Phase 2 (planned, `reqwest` 0.13) | `aws-lc-rs` (built by `aws-lc-sys`) | a C compiler and a C++ compiler | CMake, NASM, clang, bindgen, or Go |

- **Phase 1**: `ring` 0.17.14 (the version resolved on 2026-11-10) needs a C toolchain but no C++ compiler, and builds from crates.io need no Perl.
- **Phase 2**: `aws-lc-sys` builds AWS-LC with the `cc` crate and links it statically. Its build dependencies (such as the `cmake` crate) compile as Rust code but invoke no CMake binary by default, and its pre-generated bindings (for Linux gnu and musl targets on x86_64, aarch64, and i686, plus universal bindings for the other supported targets) remove any need for bindgen or clang. NASM is needed only on Windows x86 and x86-64, where prebuilt objects are the fallback; the [aws-lc-rs requirements](https://aws.github.io/aws-lc-rs/requirements/index.html) cover the platforms other than Linux.
- **Before Phase 2 lands**, add a C++ compiler to any build image that has only a C compiler (Debian's `build-essential` and Alpine's `build-base` already include both).
- **In both phases**, the provider is linked statically, so the runtime image needs no OpenSSL or other shared crypto library.

## No CA Bundle at Runtime for Outbound HTTP

- **Phase 1**: on 2026-11-10, the Matter Server needs no system CA bundle at runtime. Every outbound HTTP client in the binary, including the `rs-matter-controller` clients for DCL lookups and OTA image downloads, uses the `rustls-tls` feature of `reqwest` 0.12, which trusts only the bundled `webpki-roots` Mozilla set and never reads the system CA store, `SSL_CERT_FILE`, or `SSL_CERT_DIR`.
- **Phase 2, clients of this workspace**: the HTTP client factory (`crates/rs-matter-ws-controller/src/http_client.rs`) applies the `webpki-root-certs` Mozilla set with `tls_certs_only` instead of the system CA store that `reqwest` 0.13 uses by default, so building the client cannot fail on an image without a CA bundle.
- **Phase 2, upstream clients**: this repository does not configure them, so the property depends on upstream. The Matter Server builds the upstream DCL client at startup, and at `matter-rs@282dcca` its transport falls back to `reqwest::Client::new()`, which under `reqwest` 0.13 with the system CA store panics on a host without a CA bundle. ADR-0005 recommends that upstream adopt the same bundled set, and the smoke test below fails if the server cannot start without a CA bundle. Revisit this section when Phase 2 lands.
- The Thread Border Router REST probes (port 8081) use plain HTTP and need no trust anchors at all.
- **For operators**:
  - Images without a CA bundle (for example, a `scratch`-based image or Alpine without `ca-certificates`) need no bundle installed or mounted for the Matter Server in Phase 1, and in Phase 2 as long as the upstream clients above follow suit.
  - Installing or mounting a CA bundle, setting `SSL_CERT_FILE` or `SSL_CERT_DIR`, or adding a private CA does not change what the Matter Server trusts, so a TLS-intercepting proxy with a private CA is not trusted. The Mozilla root set changes only with a new Matter Server build.
- **Verification**: the process-level smoke test `crates/matter-rs-server/tests/compat_empty_ca_smoke.rs` runs the built `matter-server` binary with `SSL_CERT_FILE` pointing at an empty file and `SSL_CERT_DIR` at an empty directory, checks that it starts and answers `GET /health`, and checks that a client from the factory probes a Thread Border Router over plain HTTP in the same environment.
