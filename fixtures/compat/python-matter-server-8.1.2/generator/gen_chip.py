"""Start python-matter-server 8.1.2's Matter stack once on a storage directory, as its server does.

Usage (inside generator/sbx.sh, from the output directory):
    gen_chip.py <storage_dir> <vendor_id> <fabric_id>

It follows matter_server/server/server.py, stack.py, and sdk.py of python-matter-server 8.1.2
(home-assistant-libs/python-matter-server@8dd49d5): MatterStack(server) opens
<storage_dir>/chip.json through the CHIP SDK's PersistentStorage, loads or creates the first
Certificate Authority, finds or creates the FabricAdmin for (vendor_id, fabric_id), and
ChipDeviceControllerWrapper calls fabric_admin.NewController(paaTrustStorePath=...), which issues
a new controller NOC (Node ID 112233) on every start. It then shuts the controller and the stack
down as MatterServer.stop() does. No device, network, or DCL is involved.

It prints one JSON line with what the SDK reports and appends the same line to sdk-runs.jsonl in
the working directory, so derive_expected.py can cross-check the compressed Fabric ID.
"""

import json
import logging
import os
import sys
import types

from matter_server.server.stack import MatterStack


def main() -> None:
    storage_path = sys.argv[1]
    vendor_id = int(sys.argv[2], 0)
    fabric_id = int(sys.argv[3], 0)
    os.makedirs(storage_path, exist_ok=True)
    # python-matter-server keeps the PAA certificates it fetched from the DCL here; it stays
    # empty (no network), and the directory is outside the committed storage.
    paa_dir = os.path.join(os.getcwd(), "paa-root-certs")
    os.makedirs(paa_dir, exist_ok=True)
    logging.basicConfig(level=logging.WARNING)

    server = types.SimpleNamespace(
        storage_path=storage_path, vendor_id=vendor_id, fabric_id=fabric_id
    )
    stack = MatterStack(server, bluetooth_adapter_id=None, enable_server_interactions=True)
    controller = stack.fabric_admin.NewController(paaTrustStorePath=paa_dir)
    info = {
        "storage": os.path.basename(os.path.normpath(storage_path)),
        "vendor_id": vendor_id,
        "fabric_id": controller.fabricId,
        "fabric_index": controller.GetFabricIndexInternal(),
        "ca_index": stack.fabric_admin.caIndex,
        "controller_node_id": controller.nodeId,
        "compressed_fabric_id": controller.GetCompressedFabricId(),
    }
    line = json.dumps(info, sort_keys=True)
    print(line, flush=True)
    with open("sdk-runs.jsonl", "a", encoding="utf-8") as runs:
        runs.write(line + "\n")

    controller.Shutdown()
    stack.shutdown()


if __name__ == "__main__":
    main()
