"""Write a python-matter-server 8.1.2 node file (<compressed_fabric_id>.json and .json.backup).

Usage (inside generator/sbx.sh, from the output directory):
    gen_nodes.py <storage_dir> <compressed_fabric_id> <fabric_index> <vendor_id> <fabric_id>
                 [--nodes 5,6,7] [--starts 2]

Every value takes the path a real interview takes in python-matter-server 8.1.2
(home-assistant-libs/python-matter-server@8dd49d5) with the CHIP SDK of
home-assistant-chip-core 2025.7.0, except that no device answers:

1. Each attribute value is encoded with the SDK's TLVWriter, as a device would encode it, and
   decoded with TLVReader(data).get().get("Any", {}), the call the SDK's read transaction uses to
   fill tlvAttributes (chip/clusters/Attribute.py, handleAttributeData). A failed read is
   ValueDecodeFailure(None, InteractionModelError(status)), as handleAttributeData records it.
2. parse_attributes_from_read_result (matter_server/server/helpers/attributes.py) builds the
   attributes, and MatterNodeData (matter_server/common/models.py) wraps them with fixed
   timestamps and is_bridge from endpoint 1's DeviceTypeList, as
   MatterDeviceController._interview_node does (matter_server/server/device_controller.py).
3. StorageController (matter_server/server/storage.py) saves the nodes with set(..., force=True),
   as _write_node_state does, and VendorInfo runs _load_vendors() and _save_vendors() without the
   DCL fetch, so only the built-in vendors 65521 and 4939 appear. The storage is started and
   stopped <starts> times; from the second start on, vendor_info holds every key twice and the
   backup holds the previous save.

Certificates in the attributes come from chip.json: the fabric's NOC (f/<idx>/n, standing in for
the device's NOC: same issuer and format), ICAC (f/<idx>/i), and RCAC (f/<idx>/r), and the RCAC
public key (ExampleOpCredsCAKey<ca index>). The other ecosystem's Fabric is synthetic: a
throwaway root key made here with `cryptography`, in a Matter RCAC that the SDK's own converter
turns into Matter TLV. Every other value is synthetic as well.
"""

import argparse
import asyncio
import base64
import json
import math
import os
import types
from datetime import datetime

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

import chip.native

chip.native.Init(999)  # 999: no Bluetooth adapter, as python-matter-server passes it

from chip.clusters.Attribute import ValueDecodeFailure  # noqa: E402
from chip.credentials.cert import convert_x509_cert_to_chip_cert  # noqa: E402
from chip.interaction_model import InteractionModelError, Status  # noqa: E402
from chip.tlv import TLVReader, TLVWriter, float32, uint  # noqa: E402

from matter_server.common.models import MatterNodeData  # noqa: E402
from matter_server.server.const import DATA_MODEL_SCHEMA_VERSION  # noqa: E402
from matter_server.server.helpers.attributes import (  # noqa: E402
    parse_attributes_from_read_result,
)
from matter_server.server.storage import StorageController  # noqa: E402
from matter_server.server.vendor_info import VendorInfo  # noqa: E402

MATTER_RCAC_ID = x509.ObjectIdentifier("1.3.6.1.4.1.37244.1.4")

# Fixed timestamps (naive UTC, as datetime.utcnow() gives them): with microseconds, and one
# without a fraction, which orjson then writes without one.
TIMESTAMPS = {
    5: (datetime(2026, 11, 10, 4, 51, 33, 415909), datetime(2026, 11, 10, 4, 52, 7, 20304)),
    6: (datetime(2026, 11, 10, 4, 55, 12, 700001), datetime(2026, 11, 10, 4, 55, 40, 123456)),
    7: (datetime(2024, 1, 15, 10, 30, 0), datetime(2026, 11, 10, 5, 1, 2, 500)),
}
# python-matter-server stores the in-memory flag of a node when it writes it, so a node that was
# online at its last write is stored available; every node is served unavailable at startup.
STORED_AVAILABLE = {5: True, 6: False, 7: True}


def sdk_tlv_cache_value(value):
    """Encode like a device would, decode like handleAttributeData does."""
    writer = TLVWriter()
    writer.put(None, value)
    return TLVReader(bytes(writer.encoding)).get().get("Any", {})


def read_error(status):
    return ValueDecodeFailure(None, InteractionModelError(status))


def endpoint_attributes(spec):
    out = {}
    for (endpoint, cluster, attribute), value in spec.items():
        out.setdefault(endpoint, {}).setdefault(cluster, {})[attribute] = (
            value if isinstance(value, ValueDecodeFailure) else sdk_tlv_cache_value(value)
        )
    return out


def other_ecosystem_root():
    """A throwaway RCAC of another ecosystem, as Matter TLV, and its public key."""
    key = ec.generate_private_key(ec.SECP256R1())
    public_key = key.public_key()
    name = x509.Name([x509.NameAttribute(MATTER_RCAC_ID, "00000000CAFE0001")])
    ski = x509.SubjectKeyIdentifier.from_public_key(public_key)
    certificate = (
        x509.CertificateBuilder()
        .subject_name(name)
        .issuer_name(name)
        .public_key(public_key)
        .serial_number(0x5A17E57A6E0001)
        .not_valid_before(datetime(2024, 1, 1))
        # 9999-12-31T23:59:59Z: the X.509 form of the Matter "no well-defined expiration" value.
        .not_valid_after(datetime(9999, 12, 31, 23, 59, 59))
        .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
        .add_extension(
            x509.KeyUsage(
                digital_signature=False,
                content_commitment=False,
                key_encipherment=False,
                data_encipherment=False,
                key_agreement=False,
                key_cert_sign=True,
                crl_sign=True,
                encipher_only=False,
                decipher_only=False,
            ),
            critical=True,
        )
        .add_extension(ski, critical=False)
        .add_extension(
            x509.AuthorityKeyIdentifier.from_issuer_subject_key_identifier(ski), critical=False
        )
        .sign(key, hashes.SHA256())
    )
    der = certificate.public_bytes(serialization.Encoding.DER)
    public_bytes = public_key.public_bytes(
        serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint
    )
    return convert_x509_cert_to_chip_cert(der), public_bytes


def root_endpoint(node_id, network, fabric, other_root, label=""):
    other_rcac_tlv, other_root_public_key = other_root
    attributes = {
        (0, 29, 0): [{0: uint(22), 1: uint(3)}],
        (0, 29, 1): [uint(c) for c in (29, 31, 40, 48, 49, 51, 60, 62, 63)],
        (0, 29, 2): [],
        (0, 29, 3): [uint(1)],
        (0, 31, 0): [
            {1: uint(5), 2: uint(2), 3: [uint(112233)], 4: None, 254: uint(1)},
            # Another Fabric's entry, read with fabric_filtered=False: only its fabric index.
            {254: uint(2)},
        ],
        (0, 31, 2): uint(4),
        (0, 31, 3): uint(3),
        (0, 31, 4): uint(4),
        (0, 40, 0): uint(17),
        (0, 40, 1): "Example Vendor",
        (0, 40, 2): uint(0xFFF1),
        (0, 40, 3): "Example Device",
        (0, 40, 4): uint(0x8000 + node_id),
        (0, 40, 5): label,
        (0, 40, 6): "DE",
        (0, 40, 7): uint(1),
        (0, 40, 8): "1.0",
        (0, 40, 9): uint(10010),
        (0, 40, 10): "1.0.1",
        (0, 40, 15): f"SN-{node_id:04d}",
        (0, 40, 18): f"UID-{node_id:08X}",
        (0, 40, 19): {0: uint(3), 1: uint(65535)},
        (0, 40, 21): uint(0x01040000),
        (0, 40, 22): uint(1),
        (0, 48, 0): uint(0),
        (0, 48, 1): {0: uint(60), 1: uint(900)},
        (0, 48, 2): uint(2),
        (0, 48, 3): uint(2),
        (0, 48, 4): True,
        (0, 60, 0): uint(0),
        (0, 60, 1): None,
        (0, 60, 2): None,
        (0, 62, 0): [{1: fabric["noc"], 2: fabric["icac"], 254: uint(1)}, {254: uint(2)}],
        (0, 62, 1): [
            {
                1: fabric["root_public_key"],
                2: uint(fabric["vendor_id"]),
                3: uint(fabric["fabric_id"]),
                4: uint(node_id),
                5: "Home Assistant",
                254: uint(1),
            },
            {
                1: other_root_public_key,
                2: uint(0xFFF2),
                3: uint(0xF4B1C2D3E4F50617),
                4: uint(0x9C3A5E7F01234567),
                5: "",
                254: uint(2),
            },
        ],
        (0, 62, 2): uint(5),
        (0, 62, 3): uint(2),
        (0, 62, 4): [fabric["rcac"], other_rcac_tlv],
        (0, 62, 5): uint(1),
        (0, 63, 0): [],
        (0, 63, 1): [],
        (0, 63, 2): uint(3),
        (0, 63, 3): uint(3),
    }
    if network == "wifi":
        # Locally administered MAC fa:ef:ff:c0:00:<node> (base64 "+u//wAA..."), with the EUI-64
        # link-local and ULA addresses derived from it.
        mac = bytes([0xFA, 0xEF, 0xFF, 0xC0, 0x00, node_id])
        interface_id = bytes([mac[0] ^ 0x02]) + mac[1:3] + b"\xff\xfe" + mac[3:]
        attributes.update({
            (0, 49, 0): uint(1),
            (0, 49, 1): [{0: b"ExampleWiFi", 1: True}],
            (0, 49, 2): uint(10),
            (0, 49, 3): uint(20),
            (0, 49, 4): True,
            (0, 49, 5): uint(0),
            (0, 49, 6): b"ExampleWiFi",
            (0, 49, 7): None,
            (0, 49, 65532): uint(1),
            (0, 51, 0): [{
                0: "wlan0",
                1: True,
                2: None,
                3: None,
                4: mac,
                5: [bytes([192, 168, 1, 10 + node_id])],
                6: [
                    bytes.fromhex("fe80000000000000") + interface_id,
                    bytes.fromhex("fd12345678900001") + interface_id,
                ],
                7: uint(1),
            }],
            (0, 51, 1): uint(7),
            (0, 51, 2): uint(86400),
            (0, 51, 3): uint(1234),
            (0, 51, 4): uint(1),
            (0, 51, 8): False,
        })
    else:
        attributes.update({
            (0, 49, 0): uint(1),
            (0, 49, 1): [{0: bytes.fromhex("dead00beef00cafe"), 1: True}],
            (0, 49, 4): True,
            (0, 49, 5): uint(0),
            (0, 49, 6): bytes.fromhex("dead00beef00cafe"),
            (0, 49, 7): None,
            (0, 49, 65532): uint(2),
            (0, 51, 0): [{
                0: "",
                1: True,
                2: None,
                3: None,
                # Thread extended address (base64 "ji++7/48TV4=").
                4: bytes.fromhex("8e2fbeeffe3c4d5e"),
                5: [],
                6: [bytes.fromhex("fddead00beef0000000000fffe001c00")],
                7: uint(4),
            }],
            (0, 51, 1): uint(3),
            (0, 51, 2): uint(3600),
            (0, 51, 4): uint(0),
            (0, 51, 8): False,
            (0, 53, 0): uint(15),
            (0, 53, 1): uint(2),
            (0, 53, 2): "ExampleThread",
            (0, 53, 3): uint(0x1234),
            (0, 53, 4): uint(0xDEAD00BEEF00CAFE),
            (0, 53, 5): bytes.fromhex("fddead00beef0000"),
            (0, 53, 6): uint(0),
            (0, 53, 7): [{
                0: uint(0xF2A1B3C4D5E6F708),
                1: uint(12),
                2: uint(0x5C00),
                3: uint(1234),
                4: uint(56),
                5: uint(255),
                6: -70,
                7: -68,
                8: uint(0),
                9: uint(0),
                10: True,
                11: True,
                12: True,
                13: False,
            }],
            (0, 53, 8): [],
            (0, 53, 65532): uint(15),
            # Time Synchronization UTCTime: raw Matter epoch microseconds (2024-11-05T07:29:37Z).
            (0, 56, 0): uint(784111777000000),
            (0, 56, 1): uint(4),
        })
    return attributes


def global_attributes(endpoint, cluster, attribute_ids, feature_map=0, revision=1):
    listed = list(attribute_ids) + [65528, 65529, 65531, 65532, 65533]
    return {
        (endpoint, cluster, 65532): uint(feature_map),
        (endpoint, cluster, 65533): uint(revision),
        (endpoint, cluster, 65528): [],
        (endpoint, cluster, 65529): [],
        (endpoint, cluster, 65531): [uint(a) for a in listed],
    }


def node_specs(fabric, other_root):
    plug = root_endpoint(5, "wifi", fabric, other_root, label="Küche 💡")
    plug.update({
        (1, 3, 0): uint(0),
        (1, 3, 1): uint(2),
        (1, 6, 0): True,
        (1, 6, 16384): True,
        (1, 6, 16385): uint(0),
        (1, 6, 16386): uint(0),
        (1, 6, 16387): read_error(Status.UnsupportedAttribute),
        (1, 29, 0): [{0: uint(266), 1: uint(3)}],
        (1, 29, 1): [uint(3), uint(6), uint(29), uint(0x130AFC01)],
        (1, 29, 2): [],
        (1, 29, 3): [],
        # Eve (vendor 0x130A) cluster 0x130AFC01: voltage, watt, and wattAccumulated (float32).
        (1, 0x130AFC01, 0x130A0008): float32(229.7),
        (1, 0x130AFC01, 0x130A000A): float32(23.5),
        (1, 0x130AFC01, 0x130A000B): float32(1.2345),
    })
    plug.update(global_attributes(1, 6, (0, 16384, 16385, 16386, 16387), feature_map=1, revision=6))

    sensor = root_endpoint(6, "thread", fabric, other_root)
    sensor.update({
        (1, 29, 0): [{0: uint(770), 1: uint(2)}, {0: uint(0x2C), 1: uint(1)}],
        (1, 29, 1): [uint(3), uint(29), uint(1026), uint(1037), uint(0x1234FC01)],
        (1, 29, 2): [],
        (1, 29, 3): [],
        (1, 1026, 0): 2150,
        (1, 1026, 1): -4000,
        (1, 1026, 2): 12500,
        # Carbon Dioxide Concentration Measurement: MeasuredValue and its limits (float32).
        (1, 1037, 0): float32(415.3),
        (1, 1037, 1): float32(0.0),
        (1, 1037, 2): float32(5000.0),
        (1, 1037, 8): uint(0),
        (1, 1037, 9): uint(0),
        (1, 1037, 65532): uint(1),
        # A vendor cluster (vendor 0x1234) that no registry models.
        (1, 0x1234FC01, 0): 0.1,
        (1, 0x1234FC01, 1): bytes.fromhex("00ff10"),
        (1, 0x1234FC01, 2): {0: "x", 1: uint(5), 2: bytes.fromhex("fb")},
        (1, 0x1234FC01, 3): float32(math.nan),
        (1, 0x1234FC01, 4): float32(23.45),
    })

    bridge = root_endpoint(7, "wifi", fabric, other_root)
    bridge.update({
        (0, 29, 3): [uint(1), uint(2), uint(3)],
        (1, 29, 0): [{0: uint(14), 1: uint(1)}],
        (1, 29, 1): [uint(29)],
        (1, 29, 2): [],
        (1, 29, 3): [uint(2), uint(3)],
        (2, 29, 0): [{0: uint(19), 1: uint(1)}, {0: uint(256), 1: uint(3)}],
        (2, 29, 1): [uint(6), uint(29), uint(57)],
        (2, 29, 2): [],
        (2, 29, 3): [],
        (2, 57, 5): "Living Room Lamp",
        (2, 57, 17): True,
        (2, 57, 18): "bridged-2",
        (2, 6, 0): False,
        (3, 29, 0): [{0: uint(19), 1: uint(1)}, {0: uint(770), 1: uint(2)}],
        (3, 29, 1): [uint(29), uint(57), uint(1026)],
        (3, 29, 2): [],
        (3, 29, 3): [],
        (3, 57, 5): "Hall Sensor",
        (3, 57, 17): False,
        (3, 1026, 0): None,
    })
    return {5: plug, 6: sensor, 7: bridge}


def fabric_material(storage_path, fabric_index, vendor_id, fabric_id):
    with open(f"{storage_path}/chip.json", encoding="utf-8") as chip_json:
        chip_config = json.load(chip_json)
    sdk = chip_config["sdk-config"]
    ca_indices = sorted(chip_config["repl-config"]["caList"])
    ca_key = base64.b64decode(sdk[f"ExampleOpCredsCAKey{ca_indices[0]}"])
    return {
        "noc": base64.b64decode(sdk[f"f/{fabric_index:x}/n"]),
        "icac": base64.b64decode(sdk[f"f/{fabric_index:x}/i"]),
        "rcac": base64.b64decode(sdk[f"f/{fabric_index:x}/r"]),
        # P256SerializedKeypair: the 65-byte uncompressed public key, then the private scalar.
        "root_public_key": ca_key[:65],
        "vendor_id": vendor_id,
        "fabric_id": fabric_id,
    }


async def one_start(args, start_no, specs):
    loop = asyncio.get_running_loop()
    server = types.SimpleNamespace(
        storage_path=args.storage_dir,
        loop=loop,
        device_controller=types.SimpleNamespace(compressed_fabric_id=args.compressed_fabric_id),
    )
    storage = StorageController(server)
    server.storage = storage
    await storage.start()
    vendor_info = VendorInfo(server)
    vendor_info._load_vendors()  # the DCL fetch is skipped: no network
    vendor_info._save_vendors()
    if start_no == 1:
        for node_id, spec in specs.items():
            date_commissioned, last_interview = TIMESTAMPS[node_id]
            node = MatterNodeData(
                node_id=node_id,
                date_commissioned=date_commissioned,
                last_interview=last_interview,
                interview_version=DATA_MODEL_SCHEMA_VERSION,
                available=STORED_AVAILABLE[node_id],
                attributes=parse_attributes_from_read_result(endpoint_attributes(spec)),
            )
            if node_id == 5:
                node.attribute_subscriptions = {(1, 6, 0), (None, 6, None)}
            if attr_data := node.attributes.get("1/29/0"):
                node.is_bridge = any(x[0] == 14 for x in attr_data)
            storage.set("nodes", value=node, subkey=str(node_id), force=True)
        storage.set("last_node_id", max(specs), force=True)
    # Let the immediate saves that set(force=True) scheduled finish, then stop as the server does.
    await asyncio.sleep(0)
    await asyncio.gather(*[t for t in asyncio.all_tasks() if t is not asyncio.current_task()])
    await storage.stop()
    if storage._timer_handle is not None:
        storage._timer_handle.cancel()


async def generate(args):
    fabric = fabric_material(args.storage_dir, args.fabric_index, args.vendor_id, args.fabric_id)
    wanted = [int(n) for n in args.nodes.split(",")]
    specs = {n: s for n, s in node_specs(fabric, other_ecosystem_root()).items() if n in wanted}
    for start_no in range(1, args.starts + 1):
        await one_start(args, start_no, specs)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("storage_dir")
    parser.add_argument("compressed_fabric_id", type=int)
    parser.add_argument("fabric_index", type=int)
    parser.add_argument("vendor_id", type=lambda v: int(v, 0))
    parser.add_argument("fabric_id", type=lambda v: int(v, 0))
    parser.add_argument("--nodes", default="5,6,7")
    parser.add_argument("--starts", type=int, default=2)
    args = parser.parse_args()
    asyncio.run(generate(args))
    print("ok", flush=True)
    # The files are written and closed. The platform layer that chip.native.Init started has no
    # shutdown call of its own outside ChipStack, and its static destructors abort the process
    # (VerifyOrDie in src/inet/InetLayer.h), so leave without them.
    os._exit(0)


if __name__ == "__main__":
    main()
