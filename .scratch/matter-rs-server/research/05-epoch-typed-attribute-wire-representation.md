# Research: Epoch-Typed Values on `/ws` in matterjs-server, python-matter-server, and This Server

Ticket: [26](../issues/26-verify-epoch-attribute-representation-parity-on-ws.md). Written on 2026-11-10.

- **Probed at:** `matter-rs-server@542e426` (HEAD when this research started) over upstream `matter-rs@d7d3ae3`, extracted with `git archive 542e426` into `target/agent-26/tree-542e426/` (with `target/agent-26/matter-rs` pointing at the upstream checkout) and built with `CARGO_TARGET_DIR=target/agent-26/cargo`. HEAD moved to `0cd4a54` while this note was written (tickets 16, 25, and 27 and research 04 landed). Every probe ran again on `git archive 0cd4a54` (`target/agent-26/tree-0cd4a54/`) with identical output, and `codec.rs`, `custom_clusters.rs`, `services.rs`, and `codec_and_custom_clusters.rs` do not differ between the two commits. Line numbers of this server are at `542e426` unless marked `0cd4a54`.
- **Method:**
  1. Every claim about a reference server comes from its source at a pinned commit (aliases below), read from clones under `target/agent-26/upstream/`.
  2. Each reference server's conversion was then run with its own code: matterjs-server's `Converters.ts` on the matter.js packages its lockfile pins, and python-matter-server's helpers on the CHIP wheel it pins (sections 2.6 and 3.5).
  3. This server was probed through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` and through the Cluster Codec Registry directly (section 4).
  4. The Matter 1.6 inventory (section 5) was computed from the spec-derived data model XML and cross-referenced with a JSON dump of the registry.
- **Not committed:** the probes, clones, and dumps stay under `target/agent-26/` (rules 1 and 5 of [Parallel Work](../../../docs/agents/parallel-work.md)); section 9 says how to recreate them.

Citation aliases (`<alias>:path#Lx-Ly`):

| Alias | Repository and commit | What it is |
|---|---|---|
| MJS | `matter-js/matterjs-server@0bd06f222a3d51415980022c5f207705de57b8aa` | `origin/main` head on 2026-11-10 (`v1.5.6-alpha.0-20261031-362f4cc (#1231)`, 2026-10-31); the commit of research [01](01-matterjs-server-websocket-and-http-contract.md) and [02](02-ble-proxy-legacy-migration-and-custom-clusters.md) |
| MJ | `project-chip/matter.js` tag `v0.18.0` = `7e1f5d7892dcea4330828b6a82d31ffe2a04cc0b` | The matter.js MJS locks: MJS:`package-lock.json#L4073-L4210` resolves `@matter/general`, `main`, `model`, `node`, `protocol`, and `types` to `0.18.0`, and MJS:`packages/ws-controller/package.json#L45` pins `"@matter/main": "0.18.0"` |
| PMS | `home-assistant-libs/python-matter-server@4c820ed12bac349dda372031e9757c67b9fd9048` | `main` head, `git describe` `8.1.2-90-g4c820ed`; pins `home-assistant-chip-clusters==2025.7.0` and `home-assistant-chip-core==2025.7.0` (`pyproject.toml#L22`, `#L41`) like every tag since `8.1.0b1` |
| CW | `home-assistant-libs/chip-wheels@17a05013683022bc862a588ee41d549dca3327e1` | Tag `2025.7.0`; `git ls-tree` gives submodule `connectedhomeip` at `06523c2`. Of its patches only `0003-Add-raw-attribute-callback.patch` touches Python, and only `Attribute.py` (it adds `GetTLVAttributes` and `GetTLVAttribute`, patch lines 32-42) |
| SDK | `project-chip/connectedhomeip@06523c22640ceb8b89f9a11ff2325a4481a178a3` | Tag `v1.4.2.0`, the SDK the pinned wheels are built from |
| DM | `project-chip/connectedhomeip@feceb9330bf4e97aa502c4d9cded27d44538dbe4` | master head on 2026-11-10. `data_model/1.6.1/` (`spec_tag` `1.6.1-attempt-4`) is the spec-derived Matter 1.6 data model; `data_model/1.6/` holds the same epoch-typed elements |
| HA | `home-assistant/core@94f471d6c8cbd3917b3a4f65ad6355b1959cae15` | `dev` head on 2026-11-10; the Matter integration, a client of both reference servers (consumer evidence only) |

---

## Answer

1. **Both reference servers put the raw value the device reports on `/ws`:** epoch-us as microseconds and epoch-s as seconds since 2000-01-01T00:00:00Z, as unquoted JSON integers, never Unix time. This holds for `start_listening`, `get_nodes`, `get_node`, `node_added` and `node_updated`, `read_attribute`, `attribute_updated`, `diagnostics`, `node_event` data, and `device_command` and `batched_device_commands` responses, and in matterjs-server also for raw `read`, `subscribe`, and `subscription_report`. Both expect raw Matter epoch in `write_attribute` values and `device_command` payloads.
   - python-matter-server converts nothing: it serves the SDK's TLV decode (section 3).
   - matterjs-server converts twice, and the two cancel out: matter.js 0.18.0 decodes epoch types to Unix time, and matterjs-server subtracts the offset at the `/ws` boundary and adds it back on input (section 2).
2. **This server serves, and expects, Unix time for the 13 epoch-typed elements the Cluster Codec Registry models** (35 registry paths): TimeSynchronization `UTCTime`, `LocalTime`, `TimeZoneStruct.ValidAt`, `DSTOffsetStruct.ValidStarting` and `ValidUntil`, and `SetUTCTime.UTCTime`; GroupKeyManagement `GroupKeySetStruct.EpochStartTime0` to `2`; ElectricalEnergyMeasurement `EnergyMeasurementStruct.StartTimestamp` and `EndTimestamp` and `CumulativeEnergyResetStruct.ImportedResetTimestamp` and `ExportedResetTimestamp`. It serves raw Matter epoch for the other 64 epoch-typed elements of Matter 1.6.1, only because the registry does not model them (section 5). Live and migrated values agree (section 4).
3. **Verdict: parity is broken** for those 13 elements in every message type that carries them, in both directions. A client that sends the reference servers' representation to one of them gets a success result while the device receives a negative signed TLV integer, which a CHIP SDK device rejects (section 4.5). The UnitTesting cluster is modeled at the wrong attribute IDs (section 5.2).
4. **Research 01 (lines 226-228) is wrong** and ticket 21's report is right (section 7).
5. **Fix:** pass epoch values through the registry as raw Matter epoch and reject negative and out-of-range input, correct the UnitTesting IDs, drop migration's epoch exception, and amend ADR-0002 and ADR-0003 (section 8).

---

## 1. The Epoch Types in the Matter Specification

- **Definition.** Matter Core sections 7.19.2.3 (Epoch Time in Microseconds, `epoch-us`) and 7.19.2.4 (Epoch Time in Seconds, `epoch-s`). The specification is not in a public repository; two spec-derived primary sources carry its text:
  - MJ:`packages/model/src/standard/resources/epoch-us.resource.ts#L12-L15`: `xref: "core§7.19.2.3"`, "an offset, in microseconds, from 0 hours, 0 minutes, 0 seconds, on the 1st of January, 2000 UTC (the Epoch), encoded as an unsigned 64-bit scalar value". `epoch-s.resource.ts#L12-L16`: `xref: "core§7.19.2.4"`, the same offset "in seconds ... encoded as an unsigned 32-bit scalar value".
  - SDK:`src/app/zap-templates/zcl/data-model/chip/chip-types.xml#L74-L75`: `epoch_us` ("Epoch Microseconds", size 8) and `epoch_s` ("Epoch Seconds", size 4). SDK:`src/lib/support/TimeUtils.h#L102-L116`: `kChipEpochBaseYear = 2000`, `kChipEpochSecondsSinceUnixEpoch = kChipEpochDaysSinceUnixEpoch * kSecondsPerDay` with `10957` days (946684800 s), and `kChipEpochUsSinceUnixEpoch`.
  - DM:`data_model/1.6.1/clusters/TimeSync.xml#L229` spells the type `type="epoch-us"` (`UTCTime`).
- **What a device sends and accepts** is therefore an unsigned integer counted from 2000-01-01T00:00:00Z.
- **Running example:** 2024-11-05T08:49:37Z is epoch-us `784111777000000` (TLV `07 40aaee3f25c90200`) and epoch-s `784111777`; in Unix time it is `1730796577000000` and `1730796577`. Python: `(datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc) - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784111777000000`. Read as Unix microseconds, `784111777000000` is 1994-11-06; read as Matter epoch, `1730796577000000` is 2054-11-05.
- **Out of scope: event header timestamps.** EventDataIB's `EpochTimestamp` is posix-ms (Unix milliseconds), not epoch-us: MJ:`packages/types/src/protocol/types/TlvEventData.ts#L22` (`TlvPosixMs`) and SDK:`src/app/MessageDef/EventDataIB.h#L186-L187`. All three servers pass the `node_event` `timestamp` through; this note does not compare header handling further.

## 2. matterjs-server (MJS) with matter.js 0.18.0 (MJ)

### 2.1 matter.js hands its consumers Unix time

- MJ:`packages/types/src/tlv/TlvNumber.ts#L357-L363`: `MATTER_EPOCH_OFFSET = Days(10_957)`, `MATTER_EPOCH_OFFSET_S` (`946684800`), and `MATTER_EPOCH_OFFSET_US = BigInt(MATTER_EPOCH_OFFSET * 1_000)` (`946684800000000n`).
- `#L365-L386`: `TlvEpochS` is a `TlvWrapper` documented as "You can just use the normal unix epoch time (since 1970-01-01) number and it will be converted automatically". Encoding subtracts `MATTER_EPOCH_OFFSET_S` and throws `ImplementationError("Do not convert Epoch-values yourself, use TlvEpochS directly with unix epoch values.")` below 0 (`#L376-L384`); decoding is `epochS => epochS + MATTER_EPOCH_OFFSET_S` (`#L385`).
- `#L388-L409`: `TlvEpochUs` does the same with bigints: encode `BigInt(unixEpoch) - MATTER_EPOCH_OFFSET_US` (`#L399-L407`), decode `epochUs => BigInt(epochUs) + MATTER_EPOCH_OFFSET_US` (`#L408`).
- `packages/types/src/tlv/TlvWrapper.ts#L24-L29`: decoding applies `unwrap`, encoding applies `wrap`.
- `packages/types/src/tlv/TlvOfModel.ts#L147-L148` maps the model types `epoch-us` and `epoch-s` to those schemas, and every model-driven path of a ClientNode builds its schema with `TlvOfModel`: attribute and event reports (`packages/protocol/src/action/client/InputChunk.ts#L50-L56`, `#L119`, `#L139`), invoke requests (`packages/protocol/src/action/request/Invoke.ts#L235`) and responses (`packages/protocol/src/action/client/ClientInteraction.ts#L552`), and writes (`packages/protocol/src/action/request/Write.ts#L153`).
- The model agrees: the datatype defaults are already Unix-based, `epoch-us` `default: 946684800000000` and `epoch-s` `default: 946684800` (`packages/model/src/standard/elements/epoch-us.element.ts#L12`, `epoch-s.element.ts#L12`). The model encodes Matter 1.6.1 (`packages/model/src/common/Specification.ts#L72-L75`, `REVISION = "1.6.1"`).

### 2.2 matterjs-server converts back at the `/ws` boundary

All in MJS:`packages/ws-controller/src/server/Converters.ts`, which imports `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` from `@matter/main/types` (`#L10-L17`):

| Function | Lines | Epoch handling | Direction |
|---|---|---|---|
| `classifyModel` | `#L272-L297` | `epoch-s` becomes `ConvKind.EpochS`, `epoch-us` `ConvKind.EpochUS` (`#L284-L290`) | - |
| `convertMatterToWebSocket` (wrapped by `convertMatterToWebSocketTagBased` `#L410` and `convertMatterToWebSocketNameBased` `#L422`) | `#L430-L531` | `value - MATTER_EPOCH_OFFSET_S` (`#L466-L467`), `BigInt(value) - MATTER_EPOCH_OFFSET_US` (`#L469-L472`) | matter.js to wire: subtract |
| `convertWebSocketGenericToMatter` (reached through `convertWebSocketTagBasedToMatter` `#L135-L178` and `convertCommandDataToMatter` `#L183-L224`) | `#L86-L129` | `value + MATTER_EPOCH_OFFSET_S` (`#L120-L121`), `BigInt(value) + MATTER_EPOCH_OFFSET_US` (`#L122-L123`) | wire to matter.js: add |
| `convertEventToWebSocket` | `#L761-L796` | `data` goes through `convertMatterToWebSocketNameBased` (`#L791-L794`); the header `timestamp` is copied | as above |
| `convertWebsocketDataToMatter` | `#L547-L655` | adds the offsets (`#L589-L593`, `#L633-L638`) | no production caller (it only calls itself) |

The comment at `#L118` ("convert from Unix timestamps to Matter epoch") describes the opposite of the code below it; the code adds the offset, turning a wire value into the Unix value matter.js expects.

### 2.3 What each message path carries

| Path | Code (MJS `packages/ws-controller/src/`) | Wire value for raw `784111777000000` at `0/56/0` |
|---|---|---|
| `start_listening`, `get_nodes`, `get_node`, `node_added`, `node_updated`, `diagnostics` | `controller/ControllerCommandHandler.ts#L1256` reads the attribute cache, which stores converted values: `controller/AttributeDataCache.ts#L145-L153` (`updateAttribute`) and `#L376-L394` (`endpoint.stateOf(behavior)` then `convertMatterToWebSocketTagBased`) | `784111777000000` |
| `read_attribute`, raw `read`, `subscribe` priming, `subscription_report` attributes | `#convertAttributeToWebSocket`, `controller/ControllerCommandHandler.ts#L1479-L1494`, used by `#collectReport` (`#L1435-L1442`) | `784111777000000` |
| `attribute_updated` | `server/WebSocketControllerHandler.ts#L541-L562` | `784111777000000` |
| `node_event` data, and events in raw reports | `server/WebSocketControllerHandler.ts#L572-L588` and `controller/ControllerCommandHandler.ts#L1447-L1455`, both through `convertEventToWebSocket` | Matter epoch, camelCase keys |
| `device_command` and `batched_device_commands` results | `server/WebSocketControllerHandler.ts#L2440-L2463` (`convertMatterToWebSocketNameBased` with the command's `responseModel`) | Matter epoch, camelCase keys |

Test Nodes keep imported values as they are (`controller/TestNodeCommandHandler.ts#L159-L171`, "keeping original attributes as-is").

### 2.4 What it expects on input

- **`write_attribute`:** `handleWriteAttribute` converts the value with `convertWebSocketTagBasedToMatter` (`controller/ControllerCommandHandler.ts#L1642-L1651`; group writes `#L1767`), which adds the offset, and matter.js subtracts it again when it encodes. A raw Matter epoch value therefore reaches the device unchanged. A Unix value would reach the device 946684800 s too late.
- **`device_command` and `batched_device_commands`:** `#commandRequestOf` converts the payload with `convertCommandDataToMatter` (`#L1832-L1858`; groupcast `#L1806-L1816`; batched invokes call `#commandRequestOf`, `#L1866-L1880`). Keys are camelized, so `utcTime`, `UtcTime`, and `UTCTime` all match (`server/Converters.ts#L203-L207`, reproduced in section 2.6).
- **Range:** a negative raw value becomes negative again inside matter.js, which throws (`TlvNumber.ts#L376-L384`, `#L399-L407`).

### 2.5 Server-originated time and legacy migration

- **Time sync** (`--enable-time-sync`) builds `SetUtcTime`, `SetTimeZone`, and `SetDstOffset` from Unix microseconds and hands them straight to matter.js, which encodes Matter epoch (`controller/timeSyncCommands.ts#L45-L47` and `#L54-L107`, for example `validAt: regime.validFromMs === null ? MATTER_EPOCH_OFFSET_US : unixMsToEpochUs(...)` with the comment "TlvEpochUs subtracts the Matter epoch, so passing it encodes to 0"). Research 02 section 3 describes the same code. None of it goes through the `/ws` converters.
- **Legacy migration** imports python-matter-server's raw values with `convertWebSocketTagBasedToMatter` (`controller/LegacyDataInjector.ts#L356`, `#L463`), so it adds the offset and stores matter.js's Unix form, and the outbound conversion serves the raw value again. matterjs-server therefore serves a migrated epoch value exactly as python-matter-server stored it.

### 2.6 Reproduction with matterjs-server's own code

`target/agent-26/upstream/npm-matter-0.18.0/probe/epoch-probe.ts` imports MJS's unmodified `Converters.ts` and `ModelMapper.ts` and runs them on the npm packages `@matter/{general,main,model,node,protocol,types}@0.18.0` (the versions the lockfile pins; `tsx --tsconfig tsconfig.json`):

```text
matter.js TlvOfModel(UTCTime).decode(raw 784111777000000) = 1730796577000000n bigint
matter.js TlvEpochS.decode(raw 784111777) = 1730796577
wire attribute_updated: {"event":"attribute_updated","data":[1,"0/56/0",784111777000000]}
inbound write 784111777000000 -> 1730796577000000n -> TLV 0740aaee3f25c90200
inbound device_command SetUTCTime {UTCTime: 784111777000000} -> { utcTime: 1730796577000000n, granularity: 3 } -> utcTime TLV 0740aaee3f25c90200
node_event data for decoded CumulativeEnergyMeasured: {"energyImported":{"energy":12345678,"startTimestamp":784111200,"endTimestamp":784111777}}
```

### 2.7 Tests, documentation, and the dashboard

- A delegated reading of MJS's tests found none that pins the outbound subtraction (not re-verified here); `docs/` never mentions the epoch (checked: no match for `epoch` in `docs/`). The epoch tests that exist cover input and time sync (for example `packages/ws-controller/test/TimeSyncCommandsTest.ts`).
- MJS's own dashboard reads epoch-s values as Matter epoch: `packages/dashboard/src/util/time.ts#L7-L8` ("Matter epoch-s values count seconds since 2000-01-01T00:00:00Z, not the Unix epoch"), `#L14-L16` (display adds `MATTER_EPOCH_OFFSET_SECONDS`), and `#L41-L49` (input subtracts it before a command is sent). Its DoorLock, ServiceArea, EnergyEVSE, Thermostat, DeviceEnergyManagement, and CommodityTariff pages use these helpers.
- MJS's custom clusters (`packages/custom-clusters/src/clusters/*.ts`) define no epoch-typed element; its UnitTesting cluster models only `0x0017`, `0x0019`, `0x0025`, and `0x002a` (`clusters/unit-testing.ts#L72-L85`).

## 3. python-matter-server (PMS) with CHIP SDK 2025.7.0

### 3.1 The SDK it runs

PMS pins the `2025.7.0` wheels (`pyproject.toml#L22`, `#L41`), CW tag `2025.7.0` builds them from SDK `v1.4.2.0`, and only CW's patch 0003 changes Python code (`Attribute.py`, adding `GetTLVAttributes` and `GetTLVAttribute` over the existing TLV cache). Research 04 found the `8.1.2` release's behavior identical (its F4).

### 3.2 The SDK decodes and encodes epoch values as plain unsigned integers

- SDK:`src/controller/python/chip/tlv/__init__.py#L117-L126` defines `class uint(int)`, and every unsigned TLV size decodes to it (`#L602`, `#L613`, `#L624`, `#L631-L635`).
- SDK:`src/controller/python/chip/clusters/Attribute.py#L684-L699`: an attribute report becomes `TLVReader(data).get().get("Any", {})` in the TLV cache that `GetTLVAttribute(s)` and `tlvAttributes` expose.
- The cluster objects type epoch fields as `uint`: SDK:`src/controller/python/chip/clusters/Objects.py#L11139-L11152` (`UTCTime`, `typing.Union[Nullable, uint]`), `#L11038-L11056` (`SetUTCTime`: `UTCTime: uint = 0`); per a delegated reading of the same file, the GroupKeyManagement, ElectricalEnergyMeasurement, and UnitTesting epoch fields are `uint` as well (the ElectricalEnergyMeasurement event was also decoded raw in section 3.5). Event data and command responses are decoded with `FromTLV` (`Attribute.py#L715`, `Command.py#L104`), which maps tags to field names and changes no integer.
- The SDK's own commissioner sends `SetUTCTime` in Matter epoch: `src/controller/CHIPDeviceController.cpp#L3283-L3292` (`request.UTCTime = utcTime.count() - kChipEpochUsSinceUnixEpoch`).

### 3.3 What each message path carries

| Path | Code (PMS) | Wire value for raw `784111777000000` at `0/56/0` |
|---|---|---|
| `start_listening`, `get_nodes`, `get_node`, `node_added`, `node_updated`, `diagnostics`, and the stored `<compressed_fabric_id>.json` | `matter_server/server/client_handler.py#L175-L184` sends `get_nodes()`; node attributes come from `parse_attributes_from_read_result(read_response.tlvAttributes)` (`matter_server/server/device_controller.py#L643`), `GetTLVAttribute` (`#L1227`, stored at `#L1207`), and `GetTLVAttributes` (`#L1375-L1376`); the helper copies each TLV value (`matter_server/server/helpers/attributes.py#L9-L26`, `result[attribute_path] = attr_value`) | `784111777000000` |
| `read_attribute` | `device_controller.py#L778-L799` (`parse_attributes_from_read_result(result.tlvAttributes)` at `#L783`) | `784111777000000` |
| `attribute_updated` | `device_controller.py#L1217-L1221` (`(node_id, str(path), new_value)`) | `784111777000000` |
| `node_event` data | `device_controller.py#L1244-L1273` (`data=data.Data`, the `FromTLV` dataclass) | Matter epoch, SDK field names |
| `device_command` result | `device_controller.py#L702-L724` returns the SDK response object; `client_handler.py#L194-L197` and `#L237` serialize it | Matter epoch, SDK field names |

Serialization converts nothing: `matter_server/common/helpers/json.py#L14-L45` maps `uint` to `int(obj)` (`#L26-L27`) and dumps with orjson. A search of the whole repository for `epoch`, `946684800`, `utcTime`, and `SetUTCTime` finds no conversion. PMS has no raw `read` or `subscribe` command, and it never sends time to devices itself.

### 3.4 What it expects on input

- **`write_attribute`:** `parse_value(..., value_type=attribute.attribute_type.Type, allow_sdk_types=True)` (`device_controller.py#L814-L824`) turns a JSON integer into `uint` (`matter_server/common/helpers/util.py#L249-L252`), which is written to TLV unchanged.
- **`device_command`:** `dataclass_from_dict(command_cls, payload, allow_sdk_types=True)` (`device_controller.py#L702-L704`) with the SDK's field names (`UTCTime` for `SetUTCTime`), written unchanged. A negative integer fails `uint` (`tlv/__init__.py#L123-L126`).

### 3.5 Reproduction with python-matter-server's own code

`target/agent-26/upstream/py-probe/epoch_probe.py` runs PMS's `parse_attributes_from_read_result`, `json_dumps`, `parse_value`, `dataclass_from_dict`, and `MatterNodeEvent` on the `home-assistant-chip-clusters==2025.7.0` wheel, with TLV written and read by the SDK's own `TLVWriter` and `TLVReader`:

```text
start_listening/get_node attributes: {"attributes": {"0/56/0": 784111777000000}}
attribute_updated: {"event": "attribute_updated", "data": [1, "0/56/0", 784111777000000]}
device_command SetUTCTime {UTCTime: 784111777000000} -> SetUTCTime(UTCTime=784111777000000, granularity=3) UTCTime TLV 0740aaee3f25c90200
write_attribute value 784111777000000 parsed as 784111777000000
node_event: {..., "timestamp": 1730796577123, "timestamp_type": 1, "data": {"energyImported": {"energy": 12345678, "startTimestamp": 784111200, "endTimestamp": 784111777, ...}, ...}}
device_command result: {"yearDayIndex": 1, "userIndex": 2, "status": 0, "localStartTime": 784111200, "localEndTime": 784111777}
```

Research [04](04-python-matter-server-legacy-data-formats.md) (F4, lines 441-444) saw the same in a node file written by the real python-matter-server 8.1.2 code: `0/56/0` stored as `784111777000000`, which this server serves as `1730796577000000`.

## 4. This Server

### 4.1 The registry rule

- `crates/rs-matter-ws-controller/src/codec.rs#L26-L30` defines `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US`, as [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) (line 35) and [spec.md](../spec.md) (lines 13, 41, 175, and 286) require.
- Decoding adds them: `decode_tlv_with_type`, `codec.rs#L1445-L1466`.
- Encoding subtracts them: `encode_json_with_type`, `codec.rs#L1711-L1744`. A result below zero is encoded as a **signed** TLV integer (`TlvValue::Signed`, `#L1720-L1725` and `#L1737-L1742`) instead of being rejected, and an epoch-s result is not checked against `u32`.
- Every `/ws` path uses these two functions for modeled fields:
  - `build_commissioned_node_data` (`crates/rs-matter-ws-controller/src/handler.rs#L3064-L3110`), behind `start_listening`, `get_nodes`, `get_node`, `subscribe` priming, and `read`;
  - `read_attribute` (`#L4700-L4718`);
  - `attribute_updated` and raw `subscription_report` (`#L2185-L2212`, `forward_to_raw_subscriptions` at `#L2252`);
  - `node_event` (`#L2214-L2250`);
  - `device_command` request and response (`#L5011-L5016`, `#L5048-L5050`), with the batched path at `#L5127` and `#L5182`;
  - `write_attribute` (`#L4817-L4819`).
- Unmodeled fields go through `decode_tlv_unmodeled` and `encode_json_unmodeled` and keep the raw integer.

### 4.2 Live report probe

`epoch_probe_e2e.rs` (in the scratch tree's `crates/matter-rs-server/tests/`) commissions a `VirtualCommissionableDevice`, calls `start_listening`, applies device reports with `server.controller().attribute_cache().apply_attribute_report(node_id, DecodedAttrReport { endpoint_id: 0, cluster_id, attr_id, data_version: 7, value_tlv }, None)`, records an event with `attribute_cache().record_event(EventRecord { .. })`, and reads every path back through `get_node`, `get_nodes`, `start_listening`, and `read_attribute`. Output at `542e426` (identical at `0cd4a54`):

| Path (type) | Raw TLV the device reports | `attribute_updated`, `get_node`, `get_nodes`, `start_listening`, `read_attribute` (all equal) |
|---|---|---|
| `0/56/0` UTCTime (epoch-us, modeled) | `784111777000000` | `1730796577000000` |
| `0/56/5` TimeZone (`ValidAt` epoch-us) | `[{0: 3600, 1: 0, 2: "Europe/Berlin"}]` | `[{"0":3600,"1":946684800000000,"2":"Europe/Berlin"}]` |
| `0/56/6` DSTOffset (`ValidStarting`, `ValidUntil`) | `[{0: 3600, 1: 0, 2: 783306000000000}]` | `[{"0":3600,"1":946684800000000,"2":1729990800000000}]` |
| `0/56/7` LocalTime | `784115377000000` | `1730800177000000` |
| `0/145/1` CumulativeEnergyImported (epoch-s fields 1, 2) | `{0: 12345678, 1: 784111200, 2: 784111777}` | `{"0":12345678,"1":1730796000,"2":1730796577}` |
| `0/145/5` CumulativeEnergyReset | `{0: 784000000, 1: null}` | `{"0":1730684800,"1":null}` |
| `0/92/12` SmokeCoAlarm ExpiryDate (epoch-s, unmodeled) | `1099644577` | `1099644577` |
| `0/129/2` Valve AutoCloseTime (epoch-us, unmodeled) | `784111777000000` | `784111777000000` |
| `0/4294048773/32` UnitTesting `epoch_us` (unmodeled) | `784111777000000` | `784111777000000` |

- `node_event` for `CumulativeEnergyMeasured` with `energyImported` `{0: 12345678, 1: 784111200, 2: 784111777}`: `"data":{"energyImported":{"endTimestamp":1730796577,"energy":12345678,"startTimestamp":1730796000}}` (header `timestamp` `1730796577123`, `timestamp_type` `1`).
- With `--disable-auto-subscription`, `subscribe` to `0/56/0` primes `{"0/56/0": 1730796577000000}`, and the next report of raw `784115377000000` arrives as `subscription_report` `{"attributes":{"0/56/0":1730800177000000},...}`.

### 4.3 Migrated value probe

The same file copies `fixtures/compat/golden-storage/storage/` and `seal-master.key.bin` into its scratch directory, writes a node `6` with the stored values below as python-matter-server writes them, starts a Matter Server on it, and reads `start_listening` and `read_attribute` (equal for every path):

| Path | Stored by python-matter-server (raw) | Served at `542e426` |
|---|---|---|
| `0/56/0` | `784111777000000` | `1730796577000000` |
| `0/56/5` | `[{"0":3600,"1":0,"2":"Europe/Berlin"}]` | `[{"0":3600,"1":946684800000000,"2":"Europe/Berlin"}]` |
| `0/56/6` | `[{"0":3600,"1":0,"2":783306000000000}]` | `[{"0":3600,"1":946684800000000,"2":1729990800000000}]` |
| `0/56/7` | `784115377000000` | `1730800177000000` |
| `0/145/1` | `{"0":12345678,"1":784111200,"2":784111777}` | `{"0":12345678,"1":1730796000,"2":1730796577}` |
| `0/145/5` | `{"0":784000000,"1":null}` | `{"0":1730684800,"1":null}` |
| `0/92/12`, `0/129/2`, `0/4294048773/32` | `1099644577`, `784111777000000`, `784111777000000` | as stored |

Migration keeps epoch-typed attributes on the schema-less path (`contains_epoch_type`, `crates/rs-matter-ws-controller/src/legacy.rs#L2413-L2416` and `#L2433-L2444`; at `0cd4a54` `#L2422-L2425` and `#L2514-L2525`), which caches the raw TLV, so a migrated value is served exactly like a live report of the same raw value. The committed pin is ticket 21's `legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding` (`crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs#L84-L90` and `#L336`; at `0cd4a54` `#L88-L94` and `#L341`), which passes at both commits.

### 4.4 Decoded and encoded through the registry directly

`epoch_probe_registry.rs` (in the scratch tree's `crates/rs-matter-ws-controller/tests/`) calls `ClusterCodecRegistry::new()`:

| Call | Input | Result at `542e426` |
|---|---|---|
| `decode_command_tlv_to_json(0x003F, 0x02, ..)` (`KeySetReadResponse`) | `epochStartTime0` raw `784111777000000` | `"epochStartTime0":1730796577000000` |
| `encode_command_request(0x0038, "setUtcTime", ..)` | `{"utcTime": 784111777000000, "granularity": 3}` (also with key `UTCTime`) | `Struct([(0, Signed(-162573023000000)), (1, Unsigned(3))])` |
| same | `{"utcTime": 1730796577000000, "granularity": 3}` | `Struct([(0, Unsigned(784111777000000)), (1, Unsigned(3))])` |
| same | `{"utcTime": 0, "granularity": 3}` | `Struct([(0, Signed(-946684800000000)), ..])` |
| `encode_command_request(0x003F, "keySetWrite", ..)` | `epochStartTime0` raw `784111777000000` | field 3 `Signed(-162573023000000)` |
| `encode_attribute_json_to_tlv(0xFFF1FC05, 0x0030, ..)` | `784111777000000` | `Signed(-162573023000000)` |
| same | `true` (the SDK's `timed_write_boolean`) | `Err`: "type mismatch: expected signed integer for `epochUs`, got bool" |
| `encode_attribute_json_to_tlv(0xFFF1FC05, 0x0020, ..)` and `(0x0071, 0x0004, ..)` | raw values | `Unsigned`, unchanged (unmodeled) |

### 4.5 A reference-style command through the whole server

A `device_command` `SetUTCTime` on the commissioned virtual node (same probe file):

```text
{"UTCTime":784111777000000,"granularity":3} -> result Ok(Null); cached TLV 070300000000000000; read_attribute {"0/56/0":946684800000003}
{"utcTime":1730796577000000,"granularity":3} -> result Ok(Null); cached TLV 0740aaee3f25c90200; read_attribute {"0/56/0":1730796577000000}
```

The client sending the reference servers' representation gets a success result, but the invoke payload carries `utcTime` as `Signed(-162573023000000)`. The upstream facade's simulated `SetUTCTime` stores the first unsigned field it finds (`matter-rs@d7d3ae3` `crates/rs-matter-controller/src/clusters.rs#L736-L747` and `#L819-L828`), here `granularity`. A real CHIP SDK device decodes the field with `TLVReader::Get(uint64_t &)`, which rejects every signed element type with `CHIP_ERROR_WRONG_TLV_TYPE` (SDK:`src/lib/core/TLVReader.cpp#L243-L258`), so the command fails on the device.

### 4.6 Paths that bypass the registry

- **`TimeSyncManager`** builds its TLV directly from the Matter-based fields (`utc_time_matter_us`, `valid_at_matter_us`, `valid_starting_matter_us`, `valid_until_matter_us`; `crates/rs-matter-ws-controller/src/services.rs#L2085-L2160`), so it sends correct Matter epoch today and is unaffected by the registry. The Unix-based fields beside them (`utc_time`, `valid_at`, `valid_starting`, `valid_until`, filled by `unix_ms_to_wire_epoch_us`, `#L1803-L1808` and `#L1914-L1970`) are never encoded; they mirror matter.js's API (section 2.5), and their doc comments call Unix time the "wire" value. TimeSyncManager reads only non-epoch attributes from served JSON (`0/56/1`, the presence of `0/56/5`, `0/56/10`, `0/56/11`; `#L1762-L1790`).
- **Test Nodes** keep imported JSON as it is (`crates/rs-matter-ws-controller/src/test_nodes.rs#L451-L453`, writes at `#L597-L640`), so a Test Node imported from a python-matter-server or Home Assistant dump serves raw Matter epoch while a real node serves Unix time for the same attribute.
- **`LegacyDataWriter`** writes no attributes (`legacy.rs#L3103`, `attributes: BTreeMap::new()`), so no served value is written back to the Python store.
- No fixture holds an epoch-typed attribute: `fixtures/compat/` has no `56`, `63`, or `145` attribute path.

## 5. Scope: Every Epoch-Typed Element (Question 4)

### 5.1 Matter 1.6.1 standard clusters

DM `data_model/1.6.1/clusters/` has 77 `type="epoch-s"` or `type="epoch-us"` elements (56 epoch-s, 21 epoch-us), the same 77 as MJ's model. `data_model/1.6/` has the same set. The table lists each definition once, with the attributes, commands, and events that carry a struct field. "Registry" is the type `ClusterCodecRegistry::new()` gives the field at every carrier, resolved from a JSON dump of all registered schemas (identical at `542e426` and `0cd4a54`). "Today" is what this server serves for, and expects from, a raw value `R`. `X` marks a nullable field.

| Cluster | Element | Carried by | DM line | Type | Registry at `542e426` | Today | Under the fix |
|---|---|---|---|---|---|---|---|
| `0x0032` | cmd `0x01` RetrieveLogsResponse field 2 UTCTimeStamp | - | `DiagnosticLogsCluster.xml:136` | epoch-us | cluster not modeled | raw | raw (unchanged) |
| `0x0038` | attr `0x0000` UTCTime | - | `TimeSync.xml:229` | epoch-us X | Nullable(EpochUs) | Unix | raw (changes) |
| `0x0038` | TimeZoneStruct field 1 ValidAt | attr 0x0005 TimeZone; cmd 0x02 SetTimeZone | `TimeSync.xml:203` | epoch-us | EpochUs | Unix | raw (changes) |
| `0x0038` | DSTOffsetStruct field 1 ValidStarting | attr 0x0006 DSTOffset; cmd 0x04 SetDSTOffset | `TimeSync.xml:177` | epoch-us | EpochUs | Unix | raw (changes) |
| `0x0038` | DSTOffsetStruct field 2 ValidUntil | attr 0x0006 DSTOffset; cmd 0x04 SetDSTOffset | `TimeSync.xml:180` | epoch-us X | Nullable(EpochUs) | Unix | raw (changes) |
| `0x0038` | attr `0x0007` LocalTime | - | `TimeSync.xml:293` | epoch-us X | Nullable(EpochUs) | Unix | raw (changes) |
| `0x0038` | cmd `0x00` SetUTCTime field 0 UTCTime | - | `TimeSync.xml:351` | epoch-us | EpochUs | Unix | raw (changes) |
| `0x003F` | GroupKeySetStruct field 3 EpochStartTime0 | cmd 0x00 KeySetWrite; cmd 0x02 KeySetReadResponse | `Group-Key-Management-Cluster.xml:152` | epoch-us X | Nullable(EpochUs) | Unix | raw (changes) |
| `0x003F` | GroupKeySetStruct field 5 EpochStartTime1 | cmd 0x00 KeySetWrite; cmd 0x02 KeySetReadResponse | `Group-Key-Management-Cluster.xml:163` | epoch-us X | Nullable(EpochUs) | Unix | raw (changes) |
| `0x003F` | GroupKeySetStruct field 7 EpochStartTime2 | cmd 0x00 KeySetWrite; cmd 0x02 KeySetReadResponse | `Group-Key-Management-Cluster.xml:174` | epoch-us X | Nullable(EpochUs) | Unix | raw (changes) |
| `0x005C` | attr `0x000C` ExpiryDate | - | `SmokeCOAlarm.xml:236` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0071`, `0x0072`, `0x0079` | attr `0x0004` LastChangedTime | - | `ResourceMonitoring.xml:160` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0081` | attr `0x0002` AutoCloseTime | - | `ValveConfigurationControl.xml:131` | epoch-us X | cluster not modeled | raw | raw (unchanged) |
| `0x0090` | MeasurementRangeStruct field 3 StartTimestamp | attr 0x0003 Ranges; event 0x00 MeasurementPeriodRanges | `ElectricalPowerMeasurement.xml:316` | epoch-s | attribute not modeled; event not modeled | raw | raw (unchanged) |
| `0x0090` | MeasurementRangeStruct field 4 EndTimestamp | attr 0x0003 Ranges; event 0x00 MeasurementPeriodRanges | `ElectricalPowerMeasurement.xml:321` | epoch-s | attribute not modeled; event not modeled | raw | raw (unchanged) |
| `0x0090` | MeasurementRangeStruct field 5 MinTimestamp | attr 0x0003 Ranges; event 0x00 MeasurementPeriodRanges | `ElectricalPowerMeasurement.xml:335` | epoch-s | attribute not modeled; event not modeled | raw | raw (unchanged) |
| `0x0090` | MeasurementRangeStruct field 6 MaxTimestamp | attr 0x0003 Ranges; event 0x00 MeasurementPeriodRanges | `ElectricalPowerMeasurement.xml:340` | epoch-s | attribute not modeled; event not modeled | raw | raw (unchanged) |
| `0x0091` | EnergyMeasurementStruct field 1 StartTimestamp | attr 0x0001 CumulativeEnergyImported; attr 0x0002 CumulativeEnergyExported; attr 0x0003 PeriodicEnergyImported; attr 0x0004 PeriodicEnergyExported; event 0x00 CumulativeEnergyMeasured; event 0x01 PeriodicEnergyMeasured | `ElectricalEnergyMeasurement.xml:185` | epoch-s | EpochS | Unix | raw (changes) |
| `0x0091` | EnergyMeasurementStruct field 2 EndTimestamp | attr 0x0001 CumulativeEnergyImported; attr 0x0002 CumulativeEnergyExported; attr 0x0003 PeriodicEnergyImported; attr 0x0004 PeriodicEnergyExported; event 0x00 CumulativeEnergyMeasured; event 0x01 PeriodicEnergyMeasured | `ElectricalEnergyMeasurement.xml:188` | epoch-s | EpochS | Unix | raw (changes) |
| `0x0091` | CumulativeEnergyResetStruct field 0 ImportedResetTimestamp | attr 0x0005 CumulativeEnergyReset | `ElectricalEnergyMeasurement.xml:150` | epoch-s X | Nullable(EpochS) | Unix | raw (changes) |
| `0x0091` | CumulativeEnergyResetStruct field 1 ExportedResetTimestamp | attr 0x0005 CumulativeEnergyReset | `ElectricalEnergyMeasurement.xml:156` | epoch-s X | Nullable(EpochS) | Unix | raw (changes) |
| `0x0095` | CommodityPriceStruct field 0 PeriodStart | attr 0x0002 CurrentPrice; attr 0x0003 PriceForecast; cmd 0x01 GetDetailedPriceResponse; cmd 0x03 GetDetailedForecastResponse; event 0x00 PriceChange | `CommodityPrice.xml:103` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0095` | CommodityPriceStruct field 1 PeriodEnd | attr 0x0002 CurrentPrice; attr 0x0003 PriceForecast; cmd 0x01 GetDetailedPriceResponse; cmd 0x03 GetDetailedForecastResponse; event 0x00 PriceChange | `CommodityPrice.xml:106` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0097` | MessageStruct field 3 StartTime | attr 0x0000 Messages | `Messages.xml:177` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0097` | cmd `0x00` PresentMessagesRequest field 3 StartTime | - | `Messages.xml:241` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0098` | ForecastStruct field 2 StartTime | attr 0x0006 Forecast | `DeviceEnergyManagement.xml:314` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0098` | ForecastStruct field 3 EndTime | attr 0x0006 Forecast | `DeviceEnergyManagement.xml:317` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0098` | ForecastStruct field 4 EarliestStartTime | attr 0x0006 Forecast | `DeviceEnergyManagement.xml:320` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0098` | ForecastStruct field 5 LatestEndTime | attr 0x0006 Forecast | `DeviceEnergyManagement.xml:326` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0098` | cmd `0x02` StartTimeAdjustRequest field 0 RequestedStartTime | - | `DeviceEnergyManagement.xml:595` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0098` | ConstraintsStruct field 0 StartTime | cmd 0x06 RequestConstraintBasedForecast | `DeviceEnergyManagement.xml:258` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0099` | attr `0x0003` ChargingEnabledUntil | - | `EnergyEVSE.xml:279` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0099` | attr `0x0004` DischargingEnabledUntil | - | `EnergyEVSE.xml:284` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0099` | attr `0x0023` NextChargeStartTime | - | `EnergyEVSE.xml:341` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0099` | attr `0x0024` NextChargeTargetTime | - | `EnergyEVSE.xml:348` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0099` | cmd `0x02` EnableCharging field 0 ChargingEnabledUntil | - | `EnergyEVSE.xml:458` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0099` | cmd `0x03` EnableDischarging field 0 DischargingEnabledUntil | - | `EnergyEVSE.xml:480` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x00A0` | ElectricalGridConditionsStruct field 0 PeriodStart | attr 0x0001 CurrentConditions; attr 0x0002 ForecastConditions; event 0x00 CurrentConditionsChanged | `ElectricalGridConditions.xml:86` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x00A0` | ElectricalGridConditionsStruct field 1 PeriodEnd | attr 0x0001 CurrentConditions; attr 0x0002 ForecastConditions; event 0x00 CurrentConditionsChanged | `ElectricalGridConditions.xml:89` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x0E` SetYearDaySchedule field 2 LocalStartTime | - | `DoorLock.xml:1318` | epoch-s | command not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x0E` SetYearDaySchedule field 3 LocalEndTime | - | `DoorLock.xml:1321` | epoch-s | command not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x0F` GetYearDayScheduleResponse field 3 LocalStartTime | - | `DoorLock.xml:1385` | epoch-s | command not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x0F` GetYearDayScheduleResponse field 4 LocalEndTime | - | `DoorLock.xml:1388` | epoch-s | command not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x11` SetHolidaySchedule field 1 LocalStartTime | - | `DoorLock.xml:1439` | epoch-s | command not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x11` SetHolidaySchedule field 2 LocalEndTime | - | `DoorLock.xml:1442` | epoch-s | command not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x12` GetHolidayScheduleResponse field 2 LocalStartTime | - | `DoorLock.xml:1487` | epoch-s X | command not modeled | raw | raw (unchanged) |
| `0x0101` | cmd `0x12` GetHolidayScheduleResponse field 3 LocalEndTime | - | `DoorLock.xml:1491` | epoch-s X | command not modeled | raw | raw (unchanged) |
| `0x0150` | attr `0x0004` EstimatedEndTime | - | `ServiceArea.xml:220` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0201` | attr `0x0032` SetpointChangeSourceTimestamp | - | `Thermostat.xml:974` | epoch-s | attribute not modeled | raw | raw (unchanged) |
| `0x0201` | attr `0x0052` SetpointHoldExpiryTimestamp | - | `Thermostat.xml:1169` | epoch-s X | attribute not modeled | raw | raw (unchanged) |
| `0x0201` | ThermostatSuggestionStruct field 2 EffectiveTime | attr 0x0054 ThermostatSuggestions; attr 0x0055 CurrentThermostatSuggestion | `Thermostat.xml:688` | epoch-s | attribute not modeled | raw | raw (unchanged) |
| `0x0201` | ThermostatSuggestionStruct field 3 ExpirationTime | attr 0x0054 ThermostatSuggestions; attr 0x0055 CurrentThermostatSuggestion | `Thermostat.xml:691` | epoch-s | attribute not modeled | raw | raw (unchanged) |
| `0x0201` | cmd `0x07` AddThermostatSuggestion field 1 EffectiveTime | - | `Thermostat.xml:1270` | epoch-s X | command not modeled | raw | raw (unchanged) |
| `0x0431` | PredictedActivityStruct field 0 StartTimestamp | attr 0x000B PredictedActivity | `AmbientContextSensing.xml:174` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0431` | PredictedActivityStruct field 1 EndTimestamp | attr 0x000B PredictedActivity | `AmbientContextSensing.xml:191` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0504` | cmd `0x04` GetProgramGuide field 0 StartTime | - | `Channel.xml:427` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0504` | cmd `0x04` GetProgramGuide field 1 EndTime | - | `Channel.xml:430` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0504` | ProgramStruct field 2 StartTime | cmd 0x05 ProgramGuideResponse | `Channel.xml:230` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0504` | ProgramStruct field 3 EndTime | cmd 0x05 ProgramGuideResponse | `Channel.xml:233` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0506` | attr `0x0001` StartTime | - | `MediaPlayback.xml:230` | epoch-us X | cluster not modeled | raw | raw (unchanged) |
| `0x0506` | PlaybackPositionStruct field 0 UpdatedAt | attr 0x0003 SampledPosition; event 0x00 StateChanged | `MediaPlayback.xml:182` | epoch-us | cluster not modeled | raw | raw (unchanged) |
| `0x0506` | event `0x00` StateChanged field 1 StartTime | - | `MediaPlayback.xml:461` | epoch-us | cluster not modeled | raw | raw (unchanged) |
| `0x0551` | AVMetadataStruct field 1 UTCTime | no attribute, command, or event of 1.6.1 uses the struct | `CameraAVStreamManagement.xml:188` | epoch-us X | struct not modeled (the cluster is) | no wire path | no wire path |
| `0x0555` | TransportOptionsStruct field 8 ExpiryTime | attr 0x0001 CurrentConnections; cmd 0x00 AllocatePushTransport; cmd 0x01 AllocatePushTransportResponse; cmd 0x03 ModifyPushTransport; cmd 0x07 FindTransportResponse | `PushAVStreamTransport.xml:366` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0700` | attr `0x0002` StartDate | - | `CommodityTariff.xml:422` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0700` | CalendarPeriodStruct field 0 StartDate | attr 0x0005 CalendarPeriods | `CommodityTariff.xml:197` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0700` | DayStruct field 0 Date | attr 0x0006 IndividualDays; attr 0x0007 CurrentDay; attr 0x0008 NextDay | `CommodityTariff.xml:271` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0700` | attr `0x000A` CurrentDayEntryDate | - | `CommodityTariff.xml:484` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0700` | attr `0x000C` NextDayEntryDate | - | `CommodityTariff.xml:494` | epoch-s X | cluster not modeled | raw | raw (unchanged) |
| `0x0750` | EcosystemDeviceStruct field 1 DeviceNameLastEdit | attr 0x0000 DeviceDirectory | `EcosystemInformationCluster.xml:88` | epoch-us | cluster not modeled | raw | raw (unchanged) |
| `0x0750` | EcosystemDeviceStruct field 6 UniqueLocationIDsLastEdit | attr 0x0000 DeviceDirectory | `EcosystemInformationCluster.xml:128` | epoch-us | cluster not modeled | raw | raw (unchanged) |
| `0x0750` | EcosystemLocationStruct field 2 LocationDescriptorLastEdit | attr 0x0001 LocationDirectory | `EcosystemInformationCluster.xml:146` | epoch-us | cluster not modeled | raw | raw (unchanged) |
| `0x0752` | DatastoreGroupKeySetStruct field 3 EpochStartTime0 | attr 0x0004 GroupKeySetList; cmd 0x00 AddKeySet; cmd 0x01 UpdateKeySet | `JointFabricDatastoreCluster.xml:324` | epoch-us X | cluster not modeled | raw | raw (unchanged) |
| `0x0752` | DatastoreGroupKeySetStruct field 5 EpochStartTime1 | attr 0x0004 GroupKeySetList; cmd 0x00 AddKeySet; cmd 0x01 UpdateKeySet | `JointFabricDatastoreCluster.xml:335` | epoch-us X | cluster not modeled | raw | raw (unchanged) |
| `0x0752` | DatastoreGroupKeySetStruct field 7 EpochStartTime2 | attr 0x0004 GroupKeySetList; cmd 0x00 AddKeySet; cmd 0x01 UpdateKeySet | `JointFabricDatastoreCluster.xml:346` | epoch-us X | cluster not modeled | raw | raw (unchanged) |
| `0x0752` | DatastoreStatusEntryStruct field 1 UpdateTimestamp | attr 0x0006 NodeList; attr 0x0008 Status; attr 0x0009 EndpointGroupIDList; attr 0x000A EndpointBindingList; attr 0x000B NodeKeySetList; attr 0x000C NodeACLList | `JointFabricDatastoreCluster.xml:383` | epoch-s | cluster not modeled | raw | raw (unchanged) |
| `0x0B07` | attr `0x0001` MeteredQuantityTimestamp | - | `CommodityMetering.xml:94` | epoch-s X | cluster not modeled | raw | raw (unchanged) |

Summary: the registry types 13 of the 77 elements `EpochS` or `EpochUs` (35 registry paths counting every carrier), models none as a plain integer, and does not model the other 64 (63 with a wire path, plus `AVMetadataStruct`). The registry registers 40 standard clusters, not "all Matter 1.6 standard clusters" as ADR-0002 Guardrail 4 says; that gap is outside this ticket, but every cluster added under today's rule would add to the divergence (section 8.6).

### 5.2 Custom vendor and test clusters

- **UnitTesting (`0xFFF1FC05`):** the SDK defines `epoch_us` at `0x0020` and `epoch_s` at `0x0021`, both writable and not nullable (SDK:`src/app/zap-templates/zcl/data-model/chip/test-cluster.xml#L180-L181`; `Objects.py` types them `uint`). The registry models neither (`/ws` serves them raw, as the references do). Instead it declares `epochUs` (`EpochUs`) at `0x0030` and `epochS` (`EpochS`) at `0x0031` (`crates/rs-matter-ws-controller/src/custom_clusters.rs#L1243-L1244`), which the SDK defines as the booleans `timed_write_boolean` and `general_error_boolean` (`test-cluster.xml#L194-L199`). A device's boolean there still decodes (the epoch arm falls back to `decode_tlv_unmodeled`), but `write_attribute` of a boolean to either is rejected (section 4.4). MJS models only `0x0017`, `0x0019`, `0x0025`, and `0x002a` of this cluster, so it serves `0x0020` and `0x0021` raw.
- **The other custom vendor clusters and extensions** (Aqara, Draft Electrical Measurement, Eve, Heiman, IKEA, Inovelli, Neo, TCL, ThirdReality, WAGO, Yeelight, FaultInjection, SampleMei): no field is `EpochS` or `EpochUs` in the registry dump, and MJS's definitions contain no epoch type (no match for `epoch` in `packages/custom-clusters/src/`).

## 6. Verdict

Parity is broken. For the 13 modeled elements of section 5.1 this server differs from both reference servers by `946684800` s or `946684800000000` us:

- **Outbound:** in `start_listening`, `get_nodes`, `get_node`, `node_added`, `node_updated`, `diagnostics`, `read_attribute`, `read`, `attribute_updated`, `subscribe` priming, `subscription_report`, `node_event` data (ElectricalEnergyMeasurement events), and `device_command` results (`KeySetReadResponse`).
- **Inbound:** in `device_command` and `batched_device_commands` payloads (`SetUTCTime`, `SetTimeZone`, `SetDSTOffset`, `KeySetWrite`) and `write_attribute` values. A raw value is turned into a negative signed TLV integer that the device rejects, behind a success result.
- **Migration** matches live behavior: both are Unix time for these elements, so a value migrated from python-matter-server changes by 30 years on the first start.

The other 64 elements match the references only because the registry does not model them. Test Nodes match the references. The UnitTesting cluster is modeled at the wrong IDs.

## 7. Research 01 Against Ticket 21

[Research 01](01-matterjs-server-websocket-and-http-contract.md) lines 226-228 say that matterjs-server converts epoch values to Unix time on the wire by adding `MATTER_EPOCH_OFFSET_S`, citing `Converters.ts:116-121, 330-336`. At MJS:

- lines 116-121 are the end of the bytes branch and the start of the inbound epoch branch of `convertWebSocketGenericToMatter`, including the misleading comment of `#L118`; that branch adds the offset to a value coming *from* the wire (section 2.2);
- lines 330-336 are the end of `getStructMembersById` and the start of `getStructMembersByPropertyName`, with no epoch code;
- the outbound conversion subtracts (`#L466-L472`), and matter.js adds the offset when decoding (`TlvNumber.ts#L385`, `#L408`), so the wire carries raw Matter epoch (reproduced in section 2.6).

`git log -S MATTER_EPOCH_OFFSET` on the file's three historical paths finds only `90fc6eb` (2025-12-21, "initial monorepo push") and `708068d` (2025-12-28). A delegated reading of the later refactors (`e6b0d45`, `d619c2e`) found the same direction throughout and no commit with epoch code at both cited line ranges; this was not re-verified here.

Research 01's bullet is wrong; ticket 21's report (matterjs-server and python-matter-server serve raw Matter epoch) is right. ADR-0002 (line 35) and spec.md (lines 13, 41, 175, and 286) took the wrong direction from research 01. Research 02 (section 3, the `timeSyncCommands.ts` excerpt) already describes matter.js's Unix-based API correctly.

## 8. Fix Proposal

### 8.1 Cluster Codec Registry (`crates/rs-matter-ws-controller/src/codec.rs`)

- **Decode** (`decode_tlv_with_type`, `#L1445-L1466`): serve the `EpochS` and `EpochUs` TLV integer as it is, like `UInt32` and `UInt64`. Keep the two types, so the schema still says what the field is.
- **Encode** (`encode_json_with_type`, `#L1711-L1744`): accept a JSON integer (or the BigInt marker string the integer parsers already accept) as raw Matter epoch and encode it unchanged as `TlvValue::Unsigned`. Reject negative values, epoch-s values above `u32::MAX`, and epoch-us values above `u64::MAX` with `CodecError::OutOfRange`, which `device_command` and `write_attribute` already report as `InvalidArguments`. Never emit `TlvValue::Signed` for an epoch field. Both reference servers reject such values too (sections 2.4 and 3.4).
- **Constants:** `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` (`#L26-L30`, re-exported in `lib.rs#L48`) are no longer used by the codec. Keep them with a doc comment saying they convert a served raw value to Unix time, or remove them; `services.rs#L81-L84` keeps its own copies for `TimeSyncManager`.

### 8.2 UnitTesting cluster (`crates/rs-matter-ws-controller/src/custom_clusters.rs#L1212-L1250`)

Move `epochUs` (`EpochUs`) to `0x0020` and `epochS` (`EpochS`) to `0x0021`, and model `0x0030` `timedWriteBoolean` and `0x0031` `generalErrorBoolean` as `Bool` (SDK:`test-cluster.xml#L180-L181`, `#L194-L199`). Served values of `0x0020` and `0x0021` do not change; writes of booleans to `0x0030` and `0x0031` start to work.

### 8.3 Migration (`crates/rs-matter-ws-controller/src/legacy.rs`)

Remove `contains_epoch_type` and its condition in `convert_tag_based_json_to_owned_tlv` (at `0cd4a54`: `#L2422-L2425` and `#L2514-L2525`), and drop "epoch-typed attributes" from the function's doc comment (`#L2376-L2383` at `0cd4a54`). Epoch-typed attributes then go through `encode_attribute_json_to_tlv` like every other modeled attribute, with ticket 27's per-element fallback. The cached TLV stays the raw value, as today, so `/ws` serves the value python-matter-server stored and served. Nodes migrated before the fix were cached with raw TLV by the schema-less path, so they serve the right value after the fix without migrating again. This is the exception's exit condition named in the 2026-11-10 amendment of [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) (line 45).

### 8.4 TimeSyncManager (`crates/rs-matter-ws-controller/src/services.rs`)

Its TLV does not change: `ControllerNodeTimeInvokers` already encodes the `*_matter_us` fields (`#L2085-L2160`), and `services_thread_testnodes_and_camera.rs` keeps passing. Under the new rule, the doc comment of `unix_ms_to_wire_epoch_us` (`#L1803-L1808`) and the comments on the Unix-based fields (`#L1814-L1816`, `#L1830-L1832`, `#L1861-L1868`) call Unix time the wire value, which becomes wrong. Correct them, or drop the unused Unix-based fields and `unix_ms_to_wire_epoch_us`; dropping changes the assertions at `services_thread_testnodes_and_camera.rs#L395-L436`.

### 8.5 ADR, spec, and research updates

- **ADR-0002** needs an amendment in the form of its 2026-11-10 one. The decision replaces the first bullet of Guardrail 4's "Scalar and special type rules" (line 35): `epoch-s` and `epoch-us` values pass through unchanged, as seconds or microseconds since 2000-01-01T00:00:00Z, in tag-based and name-based conversion and in both directions, as matterjs-server (`0bd06f2`) and python-matter-server (`4c820ed`) serve and accept them (this note). Negative and out-of-range values are rejected with `InvalidArguments`. Rationale: sections 2, 3, and 6, the 30-year jump after migration, and the negative TLV behind a success result. Enforcement: the tests of section 8.6. Consequences: section 8.7. The wire `schema_version` stays 14, since schema 14 as the references serve it already means raw values.
- **ADR-0003's** 2026-11-10 amendment loses its epoch exception: the Decision bullet at line 41, the epoch sentences of the Rationale (line 43), the `0/56/0` pin of the Enforcement (line 44, which becomes "served as stored"), and the last sentence of the Consequences (line 45).
- **spec.md** lines 13 ("Matter-to-Unix epoch timestamp offsets"), 41 (user story 10), 175, and 286 describe the offset conversion.
- **Research 01** lines 226-228 (section 7). The wiki pages that list `MATTER_EPOCH_OFFSET_S` as a registry feature (`.scratch/wiki/architecture-baseline.md`, `audit-2026-11-09.md`, `schedules.md`) state no direction and need no change.

### 8.6 Tests and fixtures

- **Expectations that change:**
  - `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs`: the `0/56/0` pin (`#L84-L90`, `#L335-L336`; at `0cd4a54` `#L88-L94`, `#L340-L341`) changes from `UTC_TIME_UNIX_US` to `UTC_TIME_MATTER_EPOCH_US`, "served as stored, as python-matter-server serves it", and `UTC_TIME_UNIX_US` goes away.
  - `crates/rs-matter-ws-controller/tests/codec_and_custom_clusters.rs`: `epoch_s_and_epoch_us_offset_conversions` (`#L372-L417`) pins the offset at UnitTesting `0x0031` and `0x0038`/`0x0000` and `setUtcTime`. Rewrite it as a pass-through test at the corrected IDs `0x0020` and `0x0021`, with `setUtcTime` encoding raw `784111777000000` to `Unsigned(784111777000000)` and with the rejections of section 8.1.
- **New pins** (written first, failing at `0cd4a54`): an end-to-end test through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` like the section 4 probes:
  - reports of `0/56/0`, `0/56/5`, `0/56/6`, `0/56/7`, `0/145/1`, and `0/145/5` served raw in `attribute_updated`, `get_node`, `get_nodes`, `start_listening`, and `read_attribute`; the `CumulativeEnergyMeasured` event raw in `node_event`; and, with `--disable-auto-subscription`, raw in `subscribe` priming and `subscription_report`;
  - `device_command` `SetUTCTime` with `{"UTCTime": 784111777000000, "granularity": 3}` sending TLV `0740aaee3f25c90200` (through the facade's side effect, `0/56/0` then reads back `784111777000000`), and with `-1` rejected with `InvalidArguments`;
  - `KeySetReadResponse` decoded raw and `KeySetWrite` encoded raw;
  - migrated `0/56/5` and `0/145/1` served as stored, next to ticket 21's `0/56/0`.
  - Expected values are literals checked with Python `datetime`, and two of them can cite this note's reproductions with the reference servers' own code (sections 2.6 and 3.5).
- **Unchanged:** `compat_golden_storage_e2e` and `fixtures/compat/golden-storage/` (no epoch-typed attribute), and `compat_persisted_formats` (its `KeySetWrite` payload only feeds a deduplication digest).
- **Ticket 32:** if its real-format fixture set has landed, `0/56/0` leaves its `expected/pending.json`, whose test fails when a pending path starts to match. That edit changes only the set's files and `SHA256SUMS`, never `Cargo.lock` ([`fixtures/compat/README.md`](../../../fixtures/compat/README.md), guardrail 6).
- **Optional:** a known-answer vector in `compat_wire_formats.rs` for TLV `0740aaee3f25c90200` and JSON `784111777000000`.

### 8.7 Risk for clients that rely on Unix time

- **Home Assistant** reads epoch values as Matter epoch. HA:`homeassistant/components/matter/const.py#L153` defines `MATTER_2000_TO_UNIX_EPOCH_OFFSET`, and `sensor.py#L271-L290` adds it for ServiceArea `EstimatedEndTime` (`#L1777-L1780`), Thermostat `SetpointChangeSourceTimestamp` (`#L1479-L1483`), and Valve `AutoCloseTime` (`#L1763-L1766`). The registry models none of these today, which is the only reason Home Assistant shows them correctly with this server; under today's rule, modeling any of them would show them 30 years late. HA reads no TimeSynchronization or GroupKeyManagement value and only field `0` (`energy`) of `EnergyMeasurementStruct` (`sensor.py#L1215-L1246`), so the fix changes nothing Home Assistant reads. (HA's SmokeCoAlarm `ExpiryDate` sensor uses `datetime.fromtimestamp` on the raw value, `#L1317-L1321`, a Home Assistant quirk that behaves the same on all three servers.)
- **The matterjs-server dashboard** reads and writes epoch-s values as Matter epoch (section 2.7). This server's embedded dashboard (`crates/matter-rs-server/src/dashboard.rs`) interprets no epoch value, but an operator who serves the matterjs-server dashboard through the dashboard override directory sees the 13 modeled elements 30 years off today.
- **python-matter-server's client library** parses values with the SDK's `uint` types, so it expects raw values.
- **This server's own code** reads no epoch value from served JSON (section 4.6).
- **Stored state** does not change: the Attribute Cache holds device TLV, migrated epoch attributes were cached raw, and `LegacyDataWriter` writes no attributes.
- **Remaining risk:** a third-party client written against this server's Unix values sees those 13 elements move by 30 years. None is known; the ADR-0002 amendment and the release notes should say so.

### 8.8 Sequencing

Ticket 27 has landed (`bf851fa`), so the change applies to the per-element version of `convert_tag_based_json_to_owned_tlv`. [Ticket 29](../issues/29-unmodeled-float-attributes-served-as-bit-patterns.md) lists the same function and `codec.rs` among its candidate files, so the two must not run in the same wave. The implementing ticket's file list: `codec.rs` (the two epoch arms and the constants' doc comments), `custom_clusters.rs` (`unit_testing_cluster`), `legacy.rs` (`convert_tag_based_json_to_owned_tlv` and `contains_epoch_type`), `services.rs` (comments and, optionally, the Unix-based fields), the two tests of section 8.6, and a new end-to-end test file; the ADR, spec, and research edits stay with the Chief of Staff.

### 8.9 Draft of the implementing ticket

This ticket may only write this note and its own Comments, so the ticket is a draft for the Chief of Staff (the next free number is 33 at `0cd4a54`):

> **Title:** Serve and Accept Epoch-Typed Values as Raw Matter Epoch on `/ws`
>
> **What to build:** research 05 found that matterjs-server (`0bd06f2`) and python-matter-server (`4c820ed`) serve and accept `epoch-s` and `epoch-us` values as raw Matter epoch, while the Cluster Codec Registry adds `MATTER_EPOCH_OFFSET_*` on output and subtracts it on input for the 13 elements it models (TimeSynchronization, GroupKeyManagement, ElectricalEnergyMeasurement), and turns a raw input into a negative signed TLV integer. Make both registry arms pass the value through and reject negative and out-of-range values (research 05 section 8.1), correct the UnitTesting IDs (8.2), remove migration's epoch exception (8.3), and correct the TimeSyncManager comments (8.4).
>
> **File ownership:** as research 05 section 8.8.
>
> **Acceptance criteria:** the new end-to-end test of research 05 section 8.6 is written first and fails at the parent commit (paste the failure); the two changed expectations of 8.6 are updated; `codec_and_custom_clusters`, `services_thread_testnodes_and_camera`, `config_legacy_and_loaders`, `compat_wire_formats`, `legacy_octet_string_migration_e2e`, `compat_golden_storage_e2e`, and `e2e_matter_server` pass; nothing under `fixtures/` changes except ticket 32's `pending.json` if that set exists; ADR-0002 and ADR-0003 are amended (8.5).
>
> **Verification:** `cargo test -p rs-matter-ws-controller --test codec_and_custom_clusters --test services_thread_testnodes_and_camera --test config_legacy_and_loaders --test compat_wire_formats`; `cargo test -p matter-rs-server --test <new test> --test legacy_octet_string_migration_e2e --test compat_golden_storage_e2e --test e2e_matter_server`; `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)`; `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`; `cargo test -p rs-matter-ws-client --test repo_guardrails`.

## 9. Reproducing the Probes

All paths are under `target/agent-26/` (not committed).

1. **Trees:** `git archive 542e426 | tar -x -C target/agent-26/tree-542e426` (and the same for `0cd4a54`), plus `ln -s /home/gp/Projects/matter-rs target/agent-26/matter-rs` so the workspace's `../matter-rs` path dependency resolves.
2. **This server:** copy `epoch_probe_registry.rs` into the tree's `crates/rs-matter-ws-controller/tests/` and `epoch_probe_e2e.rs` into `crates/matter-rs-server/tests/`, then run `CARGO_TARGET_DIR=target/agent-26/cargo cargo test --locked --offline -p rs-matter-ws-controller --test epoch_probe_registry -- --nocapture` and `... -p matter-rs-server --test epoch_probe_e2e -- --nocapture --test-threads=1` in the tree. The registry probe also writes `registry-dump-<commit>.json`. The core calls are quoted in sections 4.2 to 4.5.
3. **matterjs-server:** clone MJS at `0bd06f2` and install the six `@matter/*` packages at `0.18.0` plus `tsx` into `upstream/npm-matter-0.18.0/`, with a `tsconfig.json` mapping `@matter-server/ws-client` to the clone's `packages/ws-client/src/index.ts`. `probe/epoch-probe.ts` imports `Converters.ts` and `ModelMapper.ts` from the clone, decodes `0740aaee3f25c90200` with `TlvOfModel(Matter.clusters(0x38).attributes(0))`, and runs `convertMatterToWebSocketTagBased`, `convertWebSocketTagBasedToMatter`, `convertCommandDataToMatter` (with `ClusterMap[0x38].commands["setutctime"]`), and `convertMatterToWebSocketNameBased`. Run with `npx tsx --tsconfig tsconfig.json probe/epoch-probe.ts`.
4. **python-matter-server:** a venv with `home-assistant-chip-clusters==2025.7.0` and `orjson`, and a PMS clone at `4c820ed` on `sys.path`. `py-probe/epoch_probe.py` stubs the `matter_server.server` package (its `__init__` imports `aiohttp`), then runs `parse_attributes_from_read_result`, `json_dumps`, `dataclass_from_dict`, `parse_value`, and `FromTLV` on TLV made by the SDK's `TLVWriter`.
5. **Inventory:** `inventory.py <DM>/data_model/1.6.1 registry-dump-542e426.json inventory-1.6.1.json` walks every attribute, command field, and event field down through structs and lists to each `epoch-s` or `epoch-us` leaf, and resolves the same tag path in the registry dump. `table_md.py` renders section 5.1.

## 10. Gaps

- No real device or simulator ran. The matter.js ClientNode path is established from source plus the TLV decode with the locked packages; the SDK path from source plus the pure-Python wheel, not the native `chip-core` library.
- The specification text is quoted through matter.js's model and the SDK's XML, not read from the specification document.
- The upstream facade simulates commands, so section 4.5 shows the TLV this server sends; the device's rejection is inferred from SDK `TLVReader::Get(uint64_t &)`, not observed.
- `node_event` header handling (this server always sends `timestamp_type` `1`, `handler.rs#L2235-L2236`) was not compared with the references.
