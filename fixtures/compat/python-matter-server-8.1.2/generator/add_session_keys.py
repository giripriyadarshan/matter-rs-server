"""Add two CASE session resumption records to a chip.json through the CHIP SDK's PersistentStorage.

Usage (inside generator/sbx.sh, from the output directory):
    add_session_keys.py <storage_dir>

A controller writes these keys after CASE with a device, which needs a device; this script writes
the same keys with synthetic secrets instead. Each record goes through the SDK's own writer,
PersistentStorage.SetSdkKey (standard padded base64 in sdk-config), with values encoded by the
SDK's TLVWriter, in the order and formats of CHIP SDK v1.4.2.0
(project-chip/connectedhomeip@06523c22640ceb8b89f9a11ff2325a4481a178a3):

- DefaultSessionResumptionStorage::Save
  (src/protocols/secure_channel/DefaultSessionResumptionStorage.cpp:100-104) writes the state,
  then the link, then the index;
- SimpleSessionResumptionStorage.cpp: the state f/<fabric index>/s/<node ID as 16 uppercase hex
  digits> is {3: resumption ID, 4: shared secret, 5: CATs as 3 little-endian uint32}
  (SaveState), the link g/s/<standard padded base64 of the resumption ID> is
  {1: fabric index, 2: node ID} (SaveLink), and the index g/sri is an array of
  {1: fabric index, 2: node ID} (SaveIndex);
- key names from src/lib/support/DefaultStorageKeyAllocator.h (FabricSession,
  SessionResumption, SessionResumptionIndex).

Both resumption IDs are chosen so that their base64 key names contain "+", "/", and "=".
"""

import base64
import os
import struct
import sys

import chip.native

chip.native.Init(999)  # 999: no Bluetooth adapter, as python-matter-server passes it

from chip.storage import PersistentStorage  # noqa: E402
from chip.tlv import TLVWriter, uint  # noqa: E402

FABRIC_INDEX = 1
# node ID -> (resumption ID, shared secret, CATs); every byte is synthetic.
SESSIONS = {
    5: (
        bytes.fromhex("fbefbeffffff00112233445566778899"),
        bytes(range(0x00, 0x20)),
        struct.pack("<3I", 0, 0, 0),
    ),
    6: (
        bytes.fromhex("3e3e3e3f3f3f0a0b0c0d0e0f10111213"),
        bytes(range(0x20, 0x40)),
        struct.pack("<3I", 0x0001_0001, 0, 0),
    ),
}


def tlv(value) -> bytes:
    writer = TLVWriter()
    writer.put(None, value)
    return bytes(writer.encoding)


def main() -> None:
    storage_path = sys.argv[1]
    storage = PersistentStorage(f"{storage_path}/chip.json")
    index = []
    for node_id, (resumption_id, shared_secret, cats) in SESSIONS.items():
        state_key = f"f/{FABRIC_INDEX:x}/s/{node_id >> 32:08X}{node_id & 0xFFFF_FFFF:08X}"
        link_key = f"g/s/{base64.b64encode(resumption_id).decode('ascii')}"
        storage.SetSdkKey(state_key, tlv({3: resumption_id, 4: shared_secret, 5: cats}))
        storage.SetSdkKey(link_key, tlv({1: uint(FABRIC_INDEX), 2: uint(node_id)}))
        index.append({1: uint(FABRIC_INDEX), 2: uint(node_id)})
        storage.SetSdkKey("g/sri", tlv(index))
        print(f"{state_key} {link_key}", flush=True)
    storage.Shutdown()
    # Every SetSdkKey already rewrote and flushed chip.json. The platform layer that
    # chip.native.Init started has no shutdown call of its own outside ChipStack, and its static
    # destructors abort the process (VerifyOrDie in src/inet/InetLayer.h), so leave without them.
    os._exit(0)


if __name__ == "__main__":
    main()
