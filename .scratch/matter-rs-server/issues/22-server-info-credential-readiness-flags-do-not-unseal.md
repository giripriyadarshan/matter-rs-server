# Decide What Server Info Credential Readiness Means When Sealed Credentials Cannot Be Unsealed

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to decide

Found on 2026-11-10 at d909e52 by [upgrade ticket 04](../../dependency-major-upgrades/issues/04-golden-storage-fixtures-and-end-to-end-compat-test.md): the Server Info credential readiness flags `wifi_credentials_set` and `thread_credentials_set` only check that a sealed envelope is stored; nothing unseals it.

- `WebSocketControllerHandler::build_server_info` (`crates/rs-matter-ws-controller/src/handler.rs:2290`) reads `ConfigStorage::wifi_credentials_set` and `thread_credentials_set` (`crates/rs-matter-ws-controller/src/config.rs:1453` and 1472).
- Those call `ServerConfigRecord::wifi_credentials_set` (line 801: an SSID plus `wifi_credentials` or `sealed_wifi_credentials`) and `thread_credentials_set` (line 810: `thread_dataset` or `sealed_thread_dataset`).
- The dependency upgrade spec assumed otherwise: "credential readiness flags (which require unsealing)" ([spec](../../dependency-major-upgrades/spec.md) line 193). [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) (line 8) and the [glossary](../../../GLOSSARY.md) (line 22) only name the fields, and [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) (line 17) ties `server_info_updated` to changes in default credential readiness.

The code that does unseal (`ConfigStorage::get_wifi_credentials`, line 1662, and `get_thread_dataset`, line 1849) handles a failure in three different ways:

- the startup Thread bootstrap ignores it (`handler.rs:1674`, `if let Ok(Some(..))`);
- commissioning with the default credentials ignores it, tries the Thread default the same way, and then returns `NetworkCredentials::AlreadyOnNetwork` (`resolve_commission_network_credentials`, `handler.rs:3740-3753`);
- commissioning with a named profile reports it as an error (`handler.rs:3716` and 3727, surfaced as `InvalidArguments`).

Observed on 2026-11-10 at d909e52 with a scratch copy of the golden storage set and a virtual Wi-Fi device reachable over IP:

| `seal-master.key` | Server Info and `get_all_credentials` | `commission_with_code`, `network_only: false` | with `"wifi_credentials_id": "guest"` |
|---|---|---|---|
| committed key | `wifi_credentials_set: true`, `wifi_ssid: "GoldenWiFi"`, `thread_credentials_set: true`; summaries listed | succeeds; the device's `staged_wifi_credentials` is `GoldenWiFi` with its passphrase | (not reached; the device was already commissioned) |
| 32 bytes of `0x42` | identical | reports success, but the device received no Wi-Fi credentials (`staged_wifi_credentials` is `None`) | fails with `InvalidArguments`: "secret seal error in ConfigStorage: AEAD decryption or AAD context verification failed" |

User-visible impact: Server Info tells clients such as Home Assistant that Wi-Fi and Thread credentials are ready when the server cannot read them. Commissioning a device that still needs network credentials then proceeds without provisioning any, and fails later or never joins the network, with an error that does not point at the seal key (inferred, not verified with hardware). Typical causes are a `seal-master.key` lost or replaced while `config.json` survives (a restore from a different backup, a remapped volume, `config.json` copied to another host) and a regression in the sealed format or in key loading, which the golden storage set guards against during the dependency upgrade. The envelope cannot reveal a replaced key: its `key_id` is the constant `DEFAULT_SEAL_KEY_ID` (`crates/matter-rs-server/src/server.rs:87`), so only a decryption attempt detects the mismatch.

Parity: matterjs-server stores `wifiCredentials` and `threadDataset` as plain strings ([research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md) section 2.4), so in matterjs-server a stored credential is always a readable one. The gap exists only because this server seals credentials.

## Options (not chosen)

1. **Presence semantics.** The flags keep meaning "configured", as today. Document that in ADR-0002 and correct the upgrade spec's Testing Decisions bullet. Unseal failures surface only where a secret is used.
2. **Validate on load and on change.** Try to unseal every stored credential when `ConfigStorage` opens and after each change. The flags mean "usable", unreadable entries are logged, and a change in usability broadcasts `server_info_updated`. The wire format stays as it is.
3. **Validate per request.** Unseal inside `build_server_info`, which runs for every WebSocket Session greeting and every `server_info_updated`. The flags are always current, but secrets are decrypted on a hot path.
4. **Fail closed.** Refuse to start when any stored credential cannot be unsealed, with an error that names `seal-master.key`. The operator restores the key or removes the credentials.
5. **Explicit state on the wire.** Keep the presence flags and add an "unreadable" indicator to Server Info or to the `get_all_credentials` summaries. This changes the wire contract: `ServerInfoMessage` uses `deny_unknown_fields` and ADR-0002 pins schema version 14 (minimum 11), so clients would need a schema decision.

Questions every option has to answer:

- Should commissioning with the default credentials keep falling back to `AlreadyOnNetwork` when stored credentials cannot be unsealed, or fail like the named path does?
- Should the startup Thread bootstrap (`handler.rs:1674`) treat an unreadable dataset the same way?
- Should a replaced key be detectable without trying to decrypt, for example through a key check value? That would add a persisted field, a storage format change, which must not land in a change that also changes a dependency version.

## File ownership

Set at triage, depending on the option. Likely candidates:

- `crates/rs-matter-ws-controller/src/config.rs`: readiness
- `crates/rs-matter-ws-controller/src/handler.rs`: `build_server_info`, `resolve_commission_network_credentials`, and the startup Thread bootstrap
- `crates/matter-rs-server/src/server.rs`: startup validation (options 2 and 4)
- `docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md`
- one new test file

## Acceptance criteria

Whichever option triage picks:

- [ ] Comments record the chosen option and the answers to the three questions, dated.
- [ ] ADR-0002 states what `wifi_credentials_set` and `thread_credentials_set` mean. If the chosen option leaves the upgrade spec's "(which require unsealing)" wrong, Comments ask the Chief of Staff to correct it.
- [ ] A new test starts a Matter Server on a scratch copy of `fixtures/compat/golden-storage/` with a wrong `seal-master.key` and pins the chosen behavior for Server Info, `get_all_credentials`, and commissioning with the default and with named credentials. With the committed key, the same test shows the default Wi-Fi credentials reaching a virtual device (`staged_wifi_credentials`).
- [ ] `compat_golden_storage_e2e` passes with no change to its files. With the committed key every option keeps `expected/server-info.json` as it is (both flags `true`); only option 4 changes what happens with a wrong key.

## Verification

Set at triage. At minimum:

```sh
cargo test -p matter-rs-server --test compat_golden_storage_e2e
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
```

## Notes

- The golden storage module test `golden_storage_config_storage_unseals_committed_credentials_with_raw_and_hex_seal_keys` (`crates/matter-rs-server/tests/compat_golden_storage_e2e.rs`) is the current proof that the committed credentials unseal; the end-to-end test there checks only the flags. Under the bite checks of upgrade ticket 04, a wrong seal key failed the module test and passed the end-to-end test.
- Commissioning that provisions credentials needs a device that is not yet on the network. The table above used a virtual device reachable over IP, so `AlreadyOnNetwork` still succeeded there.

## Comments

On 2026-11-10, the Chief of Staff triaged this ticket and chose **option 2 (validate on load and on change)**, so the flags mean "usable" and the wire format is unchanged. Answers to the open questions: (1) commissioning with the default credentials distinguishes "not configured" (keep returning `NetworkCredentials::AlreadyOnNetwork`) from "configured but unreadable" (fail with a typed error that names `seal-master.key`, like the named-profile path), and never silently proceeds without provisioning; (2) the startup Thread bootstrap logs an unreadable dataset once at error level, naming `seal-master.key`, and skips the bootstrap without failing startup; (3) no key check value, because a new persisted field is a storage format change outside this ticket. Rejected: option 1 keeps the misleading flags, option 3 decrypts on a hot path, option 4 takes the whole Matter Server down over an auxiliary feature, and option 5 changes the wire contract. Ownership for option 2: `crates/rs-matter-ws-controller/src/config.rs` (load and change validation, usable flags), `crates/rs-matter-ws-controller/src/handler.rs` (only `resolve_commission_network_credentials`, the startup Thread bootstrap near line 1674, and the `server_info_updated` broadcast on a usability change), `docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md` (flag semantics), and one new test file. Correcting the upgrade spec's Testing Decisions bullet is left to the Chief of Staff.

On 2026-11-10, option 2 was implemented as triaged: the Server Info credential readiness flags now mean "usable", and the wire format is unchanged. Files changed: `crates/rs-matter-ws-controller/src/config.rs`, `crates/rs-matter-ws-controller/src/handler.rs` (only the startup Thread bootstrap and `resolve_commission_network_credentials`), `docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md` (a pointer in Guardrail 1 and the amendment "Server Info Credential Readiness Means Usable Credentials"), and the new `crates/matter-rs-server/tests/compat_golden_storage_credential_readiness_e2e.rs`. No other file changed; `fixtures/` and `compat_golden_storage_e2e.rs` are untouched.

- **Validation on load and on change (`config.rs`)**: `ConfigStorage` unseals every stored credential, default and named, in `open_with_seal` and after each mutation in `set_wifi_credentials`, `add_named_wifi_credentials`, `remove_wifi_credentials`, `set_thread_dataset`, `add_named_thread_dataset`, and `remove_thread_dataset` (before the write, so memory and flags agree even if the write fails). It keeps the unusable ones in a set locked only under the `record` lock, and logs each credential once, at warning level, when it becomes unusable, with `config_path`, the credential, and the error. `ConfigStorage::wifi_credentials_set` and `thread_credentials_set` (and through them `build_server_info`, `diagnostic_snapshot`, and the handler's snapshot fallback) report stored and usable credentials without decrypting. `ServerConfigRecord::wifi_credentials_set` and `thread_credentials_set` keep meaning "stored", as their docs now say. `CredentialChangeOutcome` compares the usable flags and the SSID that Server Info shows only while ready.
- **Typed error**: the new `ConfigStorageError::UnreadableCredential { credential: StoredCredential, source: SealError }` (`StoredCredential`: default or named Wi-Fi or Thread) replaces `ConfigStorageError::Seal` when `get_wifi_credentials`, `get_thread_dataset`, or `NamedCredentialEntry::open_secret` cannot open an envelope. A client now reads, for example: "stored default Wi-Fi credentials cannot be unsealed with the current `seal-master.key` (AEAD decryption or AAD context verification failed: ChaCha20-Poly1305 authentication tag or AAD verification failed); restore the original `seal-master.key`, or set or remove the credential". A secret that unseals but is not UTF-8 keeps its `InvalidWifiCredentials` or `InvalidThreadDataset` error (the key is not at fault) and also counts as unusable.
- **Question 1 (`resolve_commission_network_credentials`)**: the default path now propagates errors. Default Wi-Fi credentials (tried first) or a default Thread dataset that are stored but cannot be unsealed fail with `InvalidArguments` naming the credential and `seal-master.key`, before discovery, through the existing `ConfigStorageError` mapping that the named path uses. With nothing stored it still returns `AlreadyOnNetwork`. A default dataset that does not parse now fails too, instead of falling through.
- **Question 2 (startup Thread bootstrap)**: a `match` on `get_thread_dataset(None)`; on `Err` it logs once at error level ("skipping the startup Thread credential bootstrap: the default Thread dataset cannot be read", with `config_path` and the error naming `seal-master.key`) and skips, and startup continues. Its comment claimed named datasets were seeded too; it now says default.
- **Question 3**: no key check value, and no persisted field changed.
- **`server_info_updated` on a usability change**: no edit was needed. The credential commands broadcast when `outcome.server_info_changed` (now computed from the usable flags) or when they target `"default"`, and usability can change only through those commands, because the seal key is fixed for the life of the process.
- **`get_all_credentials`**: deliberately unchanged. It lists every stored profile, readable or not, because summaries need no unsealing and a client must see a profile to replace or remove it. With the wrong key it returns exactly what it returns with the committed key, while the flags are `false`. The amendment records this.
- **Tests**: three tests over `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on scratch copies under `target/test-scratch/`, each checking that `fixtures/compat/golden-storage/` stays byte-identical. The wrong key is 32 bytes of `0x42`. The device that still needs credentials is BLE-only (a `post_connect_ip_address` and a BLE-only QR code), commissioned through the network's BLE central.
  - `golden_storage_server_info_credentials_ready_only_when_seal_master_key_unseals_them`: with the committed key, flags and SSID as in `expected/server-info.json`, and `get_all_credentials` Wi-Fi IDs and SSIDs and Thread IDs as in `expected/credentials.json`. With the wrong key, `[false, null, false]` and the same summaries; after `set_wifi_credentials` (default), both `server_info_updated` and `server_info` show `[true, "RecoveredWiFi", false]`.
  - `golden_storage_commissioning_provisions_stored_wifi_or_fails_naming_seal_master_key`: with the committed key, the device's `staged_wifi_credentials` is `GoldenWiFi` with its passphrase from `expected/credentials.json`. With the wrong key, the default credentials, `"wifi_credentials_id": "guest"`, and `"thread_dataset_id": "upstairs"` each fail with `InvalidArguments` naming `seal-master.key` and the credential, and the device is untouched (no fail-safe armed). After both defaults are removed, commissioning succeeds without credentials (`AlreadyOnNetwork`).
  - `golden_storage_startup_logs_unusable_credentials_naming_seal_master_key` (through `--log-file`): no line naming `seal-master.key` with the committed key; with the wrong key, 4 `WARNING` lines (one per credential in `expected/credentials.json`) and 1 `ERROR` line for this server's `config_path`.
- **Red before the fix**: the first two tests, at the two seams the ticket names, failed at HEAD for the ticket's reasons while their committed-key phases passed: with the wrong key Server Info reported `wifi_credentials_set: true, wifi_ssid: Some("GoldenWiFi"), thread_credentials_set: true`, and default commissioning "succeeded" (node 16). A bite run of the final test file against `git archive HEAD` code (a sibling directory with its own target, removed afterwards) failed all three tests at their first wrong-key assertion, the log test with `left: (0, 0)` and `right: (4, 1)`; a variant with only the named profiles failed on the old message "secret seal error in ConfigStorage: AEAD decryption or AAD context verification failed: ChaCha20-Poly1305 authentication tag or AAD verification failed".
- **Verification**:
  - `cargo test -p rs-matter-ws-controller -p matter-rs-server`: all 22 suites passed, including `compat_golden_storage_e2e` (2 passed, 1 ignored) and the new suite (3 passed).
  - `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)`: all OK; `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`: passed.
  - `cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings` and `cargo clippy -p matter-rs-server --lib --bins --test compat_golden_storage_credential_readiness_e2e --test compat_golden_storage_e2e -- -D warnings`: clean. With `--all-targets`, `matter-rs-server` stops at `clippy::result_large_err` in `tests/second_instance_store_lock_e2e.rs:113`, ticket 24's file, mid-edit.
  - `rustfmt --edition 2024 --check` on the three Rust files: clean.
  - `repo_guardrails` tests `zero_em_or_en_dashes_across_repository`, `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`, `zero_forbidden_glossary_synonyms_in_production_identifiers`, `serde_boundary_and_layering_invariants_enforced`, and `schedule_1_markdown_relative_links_resolve_across_repository`: passed.
  - `cargo +1.92 check -p rs-matter-ws-controller -p matter-rs-server --all-targets --locked`: clean.
- **Deviations**:
  - The device that needs credentials is BLE-only rather than the IP device of the ticket's table, as the Notes suggest; it shows the wrong-key failure happens before the device is contacted.
  - The bootstrap error carries `config_path`, as the load warnings do, so the log test can skip lines from other servers: the process-wide tracing bridge writes every event into every open `--log-file`.
- **Upgrade spec**: with option 2 the flags do come from unsealing (when `ConfigStorage` opens and after each change), so "(which require unsealing)" in the Testing Decisions bullet now holds; whether to make it more precise stays with the Chief of Staff.
- **Open questions**:
  - `set_wifi_credentials` for `"default"` with the same SSID and a blank password still keeps a stored password that cannot be unsealed: it succeeds and the flag stays `false`. Should it fail with `UnreadableCredential` instead?
  - The "Consumers" list in `fixtures/compat/golden-storage/README.md` does not name the new test, since `fixtures/` was outside this ticket's ownership.

On 2026-11-10, following the Chief of Staff's decision on the first open question, a request to keep the stored default Wi-Fi password (`set_wifi_credentials` for `"default"` with the same SSID and a blank password) now first unseals that password. If it cannot be unsealed, the request fails with `ConfigStorageError::UnreadableCredential` (on the wire `InvalidArguments`, naming the default Wi-Fi credentials and `seal-master.key`) before anything is written or broadcast. Thread datasets have no such form: `set_thread_dataset` rejects a blank dataset in `parse_thread_dataset_hex` before anything else, so nothing changed there. Files changed: `crates/rs-matter-ws-controller/src/config.rs` (`set_wifi_credentials` and its doc comment), `crates/matter-rs-server/tests/compat_golden_storage_credential_readiness_e2e.rs` (one new test), and the ADR-0002 amendment (one sentence in Decision, one item in Enforcement).

- **Test**: `golden_storage_keeping_an_unreadable_wifi_password_fails_naming_seal_master_key`. With the committed key the request succeeds, and Server Info stays as in `expected/server-info.json`. With the wrong key it fails with `InvalidArguments` naming `seal-master.key` and the default Wi-Fi credentials, `config.json` keeps its bytes and modification time, and Server Info stays `[false, null, false]`. Red before the fix: with the wrong key the request succeeded with `{}`, while the committed-key phase passed.
- **Verification**: `rustfmt --edition 2024 --check` on `config.rs`, `handler.rs`, and the test file: clean. `cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings` and `cargo clippy -p matter-rs-server --lib --bins --test compat_golden_storage_credential_readiness_e2e --test compat_golden_storage_e2e -- -D warnings`: clean. `cargo test --no-fail-fast -p rs-matter-ws-controller -p matter-rs-server`: every suite passed, the new suite with 4 tests and `compat_golden_storage_e2e` unchanged (2 passed, 1 ignored). The `repo_guardrails` dash, panic, glossary, and markdown link tests passed.
- **Observed outside this ticket**: `e2e_startup_failure_cleanup_after_controller_start` (`e2e_matter_server.rs:2086`) failed in 4 of 5 full `e2e_matter_server` runs between 05:26 and 05:31 with `ControllerStoreUnavailable { .. "Database already open. Cannot acquire lock." }`, and passed when run alone and in the last full run. The error comes from ticket 24's in-progress `controller.redb.lock` work in `server.rs`, not from this ticket's files.
