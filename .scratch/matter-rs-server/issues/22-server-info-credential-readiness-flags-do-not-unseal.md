# Decide What Server Info Credential Readiness Means When Sealed Credentials Cannot Be Unsealed

Status: ready-for-agent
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
