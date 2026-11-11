# Give the 30 s Keepalive Ping and the 5 min Flush Watchdog of ADR-0002 a Production Caller, or Retire Them

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by [ticket 43](43-node-updated-debounce-has-no-production-caller.md)'s triage (its Findings, item 1, line 103). The Chief of Staff's answer to its Q6 asked for this ticket, with a note on a guardrail for ADR mechanisms that only tests call (line 180), and its closing comment drafted both on 2026-11-11 ("Follow-up ticket drafts", draft A and the guardrail idea, lines 311-319). Line numbers below are at `matter-rs-server@5c7d5a2`, with upstream `matter-rs@438b937` (the Wave 6 pin).

[ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) Architectural Guardrail 2 (line 20) ends with the rule (line 28) that each WebSocket Session "Enforces a 30-second WebSocket control ping keepalive (resetting unanswered ping count on any pong, incoming message, or while in `Queued` mode, and terminating after `3` unanswered pings) and a 5-minute flush watchdog while frames are in flight". [`spec.md`](../spec.md) says the same (lines 24, 85, and 124), and so does the doc comment of `WebSocketSession` (`crates/rs-matter-ws-controller/src/session.rs:1081-1086`). The rule follows matterjs-server's `WebSocketConnection` ([research 01](../research/01-matterjs-server-websocket-and-http-contract.md) section 4.2, lines 469-473).

The mechanism exists, but no production code drives it:

- **Keepalive ping.** `WebSocketSession::tick_keepalive_ping` (`session.rs:1961-2002`, in the keepalive section, lines 1944-2038) resets the count in `Queued` mode; after `MAX_UNANSWERED_PINGS` (`3`, line 40) it closes the session with `1011` (`CLOSE_CODE_STALL_OR_OVERFLOW`, line 64) and returns `SessionError::PingTimeout` (lines 348-353); otherwise it raises the count and queues a `WsOutboundFrame::Ping`. Only `keepalive_ping_30s_and_flush_watchdog_5m_close_stalled_session_with_1011` (`crates/rs-matter-ws-controller/tests/ws_session_and_controller_handler.rs:432-503`) calls it (lines 458, 468, and 472), and only that test reads `PING_INTERVAL_MS` (`30_000`, `session.rs:33-34`).
- **Flush watchdog.** `check_flush_watchdog_at` (`session.rs:2004-2033`) closes the session with `1011` and returns `SessionError::FlushTimeout` (lines 344-346) once frames have waited `FLUSH_TIMEOUT_MS` (`300_000`, lines 36-37) since `flush_started_at_ms` was set (`update_flush_watchdog_clock`, lines 1020-1028). Only `check_flush_watchdog` (lines 2035-2038) calls it, and only the same test calls that (lines 493 and 496).
- **What production does.** `handle_ws_controller_connection` (`crates/matter-rs-server/src/server.rs:2520-2657`), the only production `/ws` connection loop, runs an outbound task that writes every frame that `recv_frame()` yields (lines 2557-2576) and an inbound task that reads frames (lines 2582-2639), answers a client's Ping with a Pong (lines 2622-2629), and records a Pong with `record_pong` (lines 2630-2632); the connection ends when either task ends (lines 2644-2656). It sends no ping and calls neither function, so `record_pong` and `record_inbound_activity` (`session.rs:1948-1959`) reset a count that nothing raises, and `SessionState::last_inbound_at_ms` (line 1007) is written (lines 1172 and 1953) and never read. `WebSocketControllerHandler::attach_channel_endpoint` (`crates/rs-matter-ws-controller/src/handler.rs:2645-2684`), which draft A also names, carries only text frames (`recv_text`, line 2660), and only `ws_session_and_controller_handler.rs:608` calls it.
- **Since when.** Since `f6071cf`, the commit of tickets 09 to 15 that landed them: `git log -S tick_keepalive_ping` finds only that commit, where, as now, the only reference under `crates/*/src/` outside the definitions is the call of `check_flush_watchdog_at` in `check_flush_watchdog`.
- **Diagnostics.** `WebSocketSessionSnapshot::unanswered_pings` (`session.rs:820`) is always 0 in production.

Two details matter for any driver:

- The watchdog measures how long frames wait for the outbound task to take them: `try_recv_frame` lowers `buffered_bytes` when the task takes a frame (`session.rs:2323-2325`), not when the socket accepts it. matterjs-server restarts its watchdog on each socket flush callback instead (below).
- Closing a session clears its outbox and queues a Close frame (`close_internal`, `session.rs:1051-1078`, lines 1064-1072), which an outbound task blocked in `write_all` (`server.rs:2568-2571`) never takes, so the connection outlives its closed session unless its tasks are ended. matterjs-server terminates instead of closing for this reason.

User-visible impact, to be confirmed at triage:

- **Half-open connections keep their WebSocket Session.** A client that disappears without closing TCP (a crashed host, a dropped Wi-Fi link, an expired NAT mapping) keeps its session registered, with its outbox (up to `max(1000, node_count * 20)` entries), its in-flight `device_command` entries, and, under `--disable-auto-subscription`, its raw subscriptions, whose cleanup runs only when the session closes (`session.rs:1074-1077`). This lasts while no frame is sent to it, since the Matter Server sets no TCP keepalive on accepted connections (only `set_nodelay`, `server.rs:1047`), and after a frame until the kernel's retransmission timeout (about 15 minutes with Linux defaults).
- **Idle clients behind proxies.** matterjs-server pings because "Proxies on the path (for example remote access relays) close connections that carry no traffic, and browsers never send pings on their own" (`WebSocketConnection.ts` lines 44-50 at `0bd06f2`). Without pings, an idle `/ws` client behind such a proxy, such as the dashboard in a browser, is disconnected.

Reference servers, read with `gh api` on 2026-11-11; triage confirms:

- **matterjs-server** (`matter-js/matterjs-server@0bd06f2`, `packages/ws-controller/src/server/WebSocketConnection.ts`): `DEFAULT_WATCHDOG = Minutes(5)`, `DEFAULT_KEEPALIVE = Seconds(30)`, and `MAX_UNANSWERED_PINGS = 3` (lines 68-71); a watchdog timer and a periodic keepalive timer per connection (lines 122-136); a keepalive tick that resets the count in queued mode, terminates after 3 unanswered pings, and otherwise pings (`#onKeepalive`, lines 328-339); a watchdog armed while sends are in flight and restarted on each socket flush callback (`#onFlushed`, `#armWatchdog`, and `#onWatchdog`, lines 292-326); and `#terminate` (lines 341-348), which disposes the connection and calls `ws.terminate()` instead of a graceful close, because "a half-open socket may never complete a graceful close".
- **python-matter-server 8.1.2** (`home-assistant-libs/python-matter-server@8dd49d5`): `web.WebSocketResponse(heartbeat=55)` (`matter_server/server/client_handler.py#L59`), aiohttp's ping every 55 s, after which aiohttp closes a connection that sends no pong.
- **Clients.** Triage confirms that Home Assistant's client (matter-python-client 1.5.5) and browsers answer pings; `MatterWsClient` does (`crates/rs-matter-ws-client/src/lib.rs:4110-4117`).

Candidate directions; triage chooses:

1. **Drive both from each connection.** In `handle_ws_controller_connection`, a `tokio::time::interval` of `PING_INTERVAL_MS` (missed ticks delayed) calls `tick_keepalive_ping` and `check_flush_watchdog` and, on either error, ends the connection's tasks and drops the socket, as matterjs-server terminates, before `disconnect_session` runs as today; the interval ends with the connection. The BLE Proxy's liveness loop is a precedent in this repository (`crates/rs-matter-ws-controller/src/ble_proxy.rs:1247-1286`: `tokio::time::interval_at`, a silence check, and `BleWsOutboundFrame::Terminate`). Tests drive the rules over an explicit `now`, as `check_flush_watchdog_at` already allows (a `tick_keepalive_ping_at` would match it), plus one real-time test that proves the driver is wired: the house pattern of the Chief of Staff's Q4 answer in ticket 43 (line 180).
2. **Amend ADR-0002 and retire them**, if the reference servers and the clients do not need them: describe what the Matter Server does, and remove `tick_keepalive_ping`, `check_flush_watchdog_at`, `check_flush_watchdog`, the three constants, `SessionError::PingTimeout` and `SessionError::FlushTimeout`, `WebSocketSessionSnapshot::unanswered_pings`, and the state behind them, with the parts of the test that drive them (its other assertions, lines 434-440, stay).

**Guardrail for ADR mechanisms that only tests call** (the draft's idea; triage decides whether it lands with this ticket or in its own). Ticket 43 and this ticket were found only by reading the code. A `repo_guardrails` test in `rs-matter-ws-client` could hold a table of ADR mechanisms: the ADR, the phrase that names the mechanism, and the functions that implement it, such as `tick_keepalive_ping` and `check_flush_watchdog` for ADR-0002 Guardrail 2, and `flush_node_updated_for` (`session.rs:1743`, called by `deliver_event` at line 1906) for Guardrail 3. A test seam over an explicit `now`, such as `flush_due_node_updates_at` (`handler.rs:2745`) or `check_flush_watchdog_at`, is not a mechanism and stays out of the table. The check requires that each function is called under `crates/*/src/` outside its own definition and outside `#[cfg(test)]` code, and that its ADR still contains the phrase, so the table cannot go stale silently. Per rule 5 of the parallel-work rules, it is a pure function over source text, proved by permanent synthetic-violation tests: a source set whose only caller is under `tests/` fails, and one with a production caller passes. A table beats scanning every backticked identifier in the ADRs, most of which are wire terms, not functions; rustc and Clippy cannot help, since a `pub` item of a library always counts as used. [Ticket 45](45-docs-cite-only-existing-rust-items.md)'s check already splits Rust sources into tokens, dropping comments and keeping string literals apart from identifiers (`lex_rust`, `crates/rs-matter-ws-client/tests/repo_guardrails.rs:5204`), and classifies them (`RustSourceKind`, lines 5425-5433: a member's `src/` is production, and its string literals count only above a column-0 `#[cfg(test)]`), which the new check could reuse. On today's tree its live test fails for `tick_keepalive_ping` and `check_flush_watchdog`, so it lands with direction 1, or with direction 2 without their rows.

## File ownership

Set at triage from the chosen direction. Candidates, at `matter-rs-server@5c7d5a2`:

- `crates/matter-rs-server/src/server.rs`: `handle_ws_controller_connection` (lines 2520-2657). [Ticket 50](50-event-bridges-stop-at-their-first-lagged.md) proposes edits in two other regions of this file (lines 923-939 and 981-990).
- `crates/rs-matter-ws-controller/src/session.rs`: the keepalive section (lines 1944-2038); with direction 2 also the constants (lines 33-40), `SessionError::FlushTimeout` and `PingTimeout` (lines 344-353), `WebSocketSessionSnapshot::unanswered_pings` with its raw, `TryFrom`, `From`, and `snapshot()` lines (820, 866, 939, 971, and 2446), the state fields (lines 1006-1008) with their initializers (lines 1171-1173), and the doc comment of `WebSocketSession` (lines 1081-1086).
- `crates/rs-matter-ws-controller/src/lib.rs`: the `pub use crate::session::{..}` list (lines 108-117), only with direction 2.
- `crates/matter-rs-server/tests/websocket_session_keepalive_e2e.rs` (new; triage sets its name), using `crates/matter-rs-server/tests/support/mod.rs` read-only.
- `crates/rs-matter-ws-controller/tests/ws_session_and_controller_handler.rs`: only `keepalive_ping_30s_and_flush_watchdog_5m_close_stalled_session_with_1011` (lines 432-503).
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: a new appended block, only if the guardrail lands here. If [ticket 51](51-split-repo-guardrails-into-suites-per-concern.md) splits that file into suites first, the block goes in the suite that ticket 51 names.
- Unchanged: `attach_channel_endpoint` (unless triage gives channel endpoints the watchdog), every manifest, everything under `fixtures/`, the ADRs, `spec.md`, and `CODING_STANDARDS.md` (put proposed doc text in Comments), and upstream.

## Acceptance criteria

- [ ] **ADR-0002 and the code agree.** Either production code pings every `/ws` WebSocket Session every 30 s, ends it after 3 unanswered pings, and ends it when its outbound frames stall for 5 min, or an ADR-0002 amendment, proposed in Comments, describes what the Matter Server does and the unused API is gone.
- [ ] **The connection ends, not only the session.** When the keepalive or the watchdog gives up, the connection's tasks end and its socket is dropped even while the outbound task is blocked in a write, and `disconnect_session` releases the session with its outbox, raw subscriptions, and in-flight `device_command` entries.
- [ ] **Observable through the seam.** Through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`: a `MatterWsClient`, which answers pings, stays connected across more than 3 intervals, and a raw TCP client that completes the `/ws` upgrade and then neither reads nor answers is disconnected, its session gone from `WebSocketControllerHandler::diagnostic_snapshot()`, within bounds that cannot flake (triage decides how: an explicit `now`, a paused Tokio clock, or real-time margins as wide as ticket 43's).
- [ ] **Test first.** The new test is written first and fails before the change (paste the failure into Comments).
- [ ] **No regression.** `ws_session_and_controller_handler` (including the keepalive test, unless direction 2 removes what it tests), `e2e_matter_server`, `compat_wire_e2e`, and `node_availability_e2e` pass.
- [ ] **Guardrail, if it lands here.** A pure checker and a live test in `crates/rs-matter-ws-client/tests/repo_guardrails.rs` (or the suite that ticket 51 names) fail when a function of the table has no caller under `crates/*/src/` outside its own definition and outside `#[cfg(test)]` code, or when its ADR no longer contains the mechanism's phrase, naming the ADR, the phrase, and the function. Permanent pure `bite_` tests (parallel-work rule 5) cover a function called only under `tests/`, one called only in `#[cfg(test)]` code, one called only in its own definition, one with a production caller, and a phrase missing from its ADR.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a49 \
    'test -p matter-rs-server --test websocket_session_keepalive_e2e --test e2e_matter_server --test compat_wire_e2e --test node_availability_e2e --no-fail-fast' \
    'test -p rs-matter-ws-controller --test ws_session_and_controller_handler --no-fail-fast' \
    'test -p rs-matter-ws-client --test repo_guardrails' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server -p rs-matter-ws-client --all-targets -- -D warnings'
```

Use the upstream commit that the brief names if it is not `438b937` (parallel-work rule 11), and the suite names that triage sets.

## Notes

- **Severity.** Medium: every half-open connection keeps a WebSocket Session and what it owns, including device subscriptions under `--disable-auto-subscription`, for an unbounded time, and an idle client behind a proxy that closes silent connections is disconnected; both happen silently. Low if triage finds that neither happens in practice.
- **Precedent.** Ticket 43 closed the same kind of gap for the `node_updated` debounce of ADR-0002 Guardrail 3 with its direction 1.
- **Docs.** ADR-0002 line 28, `spec.md` lines 24, 85, and 124, and the doc comment of `WebSocketSession` (`session.rs:1081-1086`) change with direction 2; with direction 1, ADR-0002 line 28 should say whether the Matter Server terminates the connection or closes it with `1011`. Put proposed doc text in Comments, and, if the guardrail lands here, text for [`CODING_STANDARDS.md`](../../../CODING_STANDARDS.md) Section 5 and the schedule that runs the check.

## Comments
