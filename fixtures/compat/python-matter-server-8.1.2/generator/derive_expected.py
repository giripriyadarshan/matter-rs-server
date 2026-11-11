"""Derive the expected/ files of the python-matter-server-8.1.2 fixture set from the generated storages.

Usage (inside generator/sbx.sh, from the output directory, after the other steps):
    derive_expected.py

Reads storage-ha/ and storage-multi-fabric/ and sdk-runs.jsonl (written by gen_chip.py), and
writes expected/server-info.json, expected/fabric-certificates.json, expected/chip-config.json,
and expected/nodes.json. Nothing here uses matter-rs-server code. The sources are:

- chip.json values: Python base64 and the CHIP SDK's TLVReader (chip.tlv of
  home-assistant-chip-core 2025.7.0), with the Matter certificate tags of SDK v1.4.2.0
  src/credentials/CHIPCert.h:68-91 and the DN attribute tags of src/lib/asn1/gen_asn1oid.py.
- X.509 certificates: Python `cryptography`, over ExampleCARootCert<ca> and
  ExampleCAIntermediateCert<ca> as stored, and over the SDK's own convert_chip_cert_to_x509_cert
  of the controller NOC f/<idx>/n (chip.json keeps no DER form of it).
- Compressed Fabric ID: the value GetCompressedFabricId() returned during generation
  (sdk-runs.jsonl), which must equal HKDF-SHA256 over the RCAC public key without 0x04, salt the
  Fabric ID (8 bytes, big-endian), info "CompressedFabric", 8 bytes, computed twice: with
  `cryptography` and with an RFC 5869 HKDF over hmac and hashlib.
- IPK: HKDF-SHA256 of "temporary ipk 01" (SDK src/controller/python/OpCredsBinding.cpp:629-632)
  with the compressed Fabric ID as salt and info "GroupKey v1.0", 16 bytes, which must equal the
  key stored in f/<idx>/k/0.
- Nodes: python-matter-server 8.1.2's own startup and wire path (StorageController's
  json_loads, dataclass_from_dict(MatterNodeData, ..., strict=True), available = False as
  matter_server/server/device_controller.py:219 sets it, and json_dumps as client_handler.py
  sends start_listening results), read back with orjson, which keeps the last duplicate key.
  The .json.backup file must give the same nodes, so they also stand for a fallback to it.

Every cross-check that fails stops the script: the SDK converts each TLV certificate back to
the stored DER byte for byte, the DER and TLV forms agree on every field, each subject key
identifier is the SHA-1 of the 65-byte public key, each signature verifies with its issuer's
key, and each raw CA key's private scalar derives its public key. It also checks that
storage-ha's node file holds each case that ticket 32 lists, and prints where the served nodes
differ from the stored ones.
"""

import base64
import hashlib
import hmac
import json
import os
from datetime import datetime, timedelta, timezone

import orjson
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

import chip.native

chip.native.Init(999)  # convert_chip_cert_to_x509_cert needs the initialized native library

from chip.credentials.cert import convert_chip_cert_to_x509_cert  # noqa: E402
from chip.tlv import TLVList, TLVReader  # noqa: E402

from matter_server.common.helpers.json import json_dumps, json_loads  # noqa: E402
from matter_server.common.helpers.util import dataclass_from_dict  # noqa: E402
from matter_server.common.models import MatterNodeData  # noqa: E402

STORAGES = ("storage-ha", "storage-multi-fabric")
MATTER_EPOCH = datetime(2000, 1, 1, tzinfo=timezone.utc)
DEFAULT_IPK_EPOCH_KEY = b"temporary ipk 01"

# DN attribute types: OID (X.509) and TLV tag (CHIP SDK gen_asn1oid.py), with the value format.
DN_ATTRIBUTES = {
    17: ("1.3.6.1.4.1.37244.1.1", "matter-node-id", "%016X"),
    18: ("1.3.6.1.4.1.37244.1.2", "matter-firmware-signing-id", "%016X"),
    19: ("1.3.6.1.4.1.37244.1.3", "matter-icac-id", "%016X"),
    20: ("1.3.6.1.4.1.37244.1.4", "matter-rcac-id", "%016X"),
    21: ("1.3.6.1.4.1.37244.1.5", "matter-fabric-id", "%016X"),
    22: ("1.3.6.1.4.1.37244.1.6", "matter-noc-cat", "%08X"),
    1: ("2.5.4.3", "common-name", None),
}
DN_NAMES_BY_OID = {oid: name for oid, name, _ in DN_ATTRIBUTES.values()}
KEY_USAGE_BITS = [
    (0x0001, "digitalSignature"),
    (0x0002, "nonRepudiation"),
    (0x0004, "keyEncipherment"),
    (0x0008, "dataEncipherment"),
    (0x0010, "keyAgreement"),
    (0x0020, "keyCertSign"),
    (0x0040, "cRLSign"),
    (0x0080, "encipherOnly"),
    (0x0100, "decipherOnly"),
]
KEY_PURPOSES = {1: "serverAuth", 2: "clientAuth", 3: "codeSigning", 4: "emailProtection",
                5: "timeStamping", 6: "OCSPSigning"}
KEY_PURPOSE_OIDS = {
    "1.3.6.1.5.5.7.3.1": "serverAuth",
    "1.3.6.1.5.5.7.3.2": "clientAuth",
    "1.3.6.1.5.5.7.3.3": "codeSigning",
    "1.3.6.1.5.5.7.3.4": "emailProtection",
    "1.3.6.1.5.5.7.3.8": "timeStamping",
    "1.3.6.1.5.5.7.3.9": "OCSPSigning",
}


def check(condition, message):
    if not condition:
        print(f"derive_expected.py: check failed: {message}", flush=True)
        os._exit(1)  # see main(): skip the native library's static destructors


def tlv(raw):
    return TLVReader(raw).get()["Any"]


def iso(moment):
    return moment.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def matter_epoch_seconds(moment):
    return int((moment - MATTER_EPOCH).total_seconds())


def validity(epoch_seconds, no_expiration_allowed):
    if epoch_seconds == 0 and no_expiration_allowed:
        return None
    return iso(MATTER_EPOCH + timedelta(seconds=epoch_seconds))


def hkdf_sha256_rfc5869(ikm, salt, info, length):
    prk = hmac.new(salt, ikm, hashlib.sha256).digest()
    okm, block, counter = b"", b"", 1
    while len(okm) < length:
        block = hmac.new(prk, block + info + bytes([counter]), hashlib.sha256).digest()
        okm += block
        counter += 1
    return okm[:length]


def hkdf_sha256(ikm, salt, info, length):
    derived = HKDF(algorithm=hashes.SHA256(), length=length, salt=salt, info=info).derive(ikm)
    check(derived == hkdf_sha256_rfc5869(ikm, salt, info, length), "the two HKDF implementations agree")
    return derived


def compressed_fabric_id(root_public_key, fabric_id):
    out = hkdf_sha256(root_public_key[1:], fabric_id.to_bytes(8, "big"), b"CompressedFabric", 8)
    return int.from_bytes(out, "big")


def der_dn(name):
    out = []
    for attribute in name:
        attribute_name = DN_NAMES_BY_OID.get(attribute.oid.dotted_string, attribute.oid.dotted_string)
        out.append([attribute_name, attribute.value])
    return out


def tlv_dn(dn_list):
    out = []
    for tag, value in dn_list:
        _, name, value_format = DN_ATTRIBUTES[tag & 0x7F]
        out.append([name, value_format % value if value_format else value])
    return out


def ber_integer_bytes(number):
    length = max(1, (number.bit_length() + 8) // 8)
    return number.to_bytes(length, "big", signed=True)


def der_certificate_fields(der, source):
    certificate = x509.load_der_x509_certificate(der)
    extensions = {e.oid.dotted_string: e.value for e in certificate.extensions}
    basic = extensions.get("2.5.29.19")
    key_usage = extensions.get("2.5.29.15")
    eku = extensions.get("2.5.29.37")
    ski = extensions.get("2.5.29.14")
    aki = extensions.get("2.5.29.35")
    usage = []
    if key_usage is not None:
        flags = [
            key_usage.digital_signature, key_usage.content_commitment, key_usage.key_encipherment,
            key_usage.data_encipherment, key_usage.key_agreement, key_usage.key_cert_sign,
            key_usage.crl_sign,
            key_usage.key_agreement and key_usage.encipher_only,
            key_usage.key_agreement and key_usage.decipher_only,
        ]
        usage = [name for (_, name), on in zip(KEY_USAGE_BITS, flags) if on]
    not_after = certificate.not_valid_after_utc
    no_expiration = not_after == datetime(9999, 12, 31, 23, 59, 59, tzinfo=timezone.utc)
    public_key = certificate.public_key().public_bytes(
        serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint
    )
    return certificate, {
        "source": source,
        "serial": ber_integer_bytes(certificate.serial_number).hex(),
        "signature_algorithm": certificate.signature_algorithm_oid._name,
        "issuer": der_dn(certificate.issuer),
        "not_before": iso(certificate.not_valid_before_utc),
        "not_before_matter_epoch_s": matter_epoch_seconds(certificate.not_valid_before_utc),
        "not_after": None if no_expiration else iso(not_after),
        "not_after_matter_epoch_s": 0 if no_expiration else matter_epoch_seconds(not_after),
        "subject": der_dn(certificate.subject),
        "public_key": public_key.hex(),
        "basic_constraints": None if basic is None else {"is_ca": basic.ca, "path_len": basic.path_length},
        "key_usage": usage,
        "extended_key_usage": [] if eku is None else [KEY_PURPOSE_OIDS[o.dotted_string] for o in eku],
        "subject_key_identifier": None if ski is None else ski.digest.hex(),
        "authority_key_identifier": None if aki is None else aki.key_identifier.hex(),
    }


def tlv_certificate_fields(raw, source):
    cert = tlv(raw)
    extensions = dict(cert[10])
    basic = extensions.get(1)
    usage_flags = extensions.get(2, 0)
    check(cert[2] == 1 and cert[7] == 1 and cert[8] == 1, f"{source} is ECDSA-SHA256 on prime256v1")
    return cert, {
        "source": source,
        "serial": cert[1].hex(),
        "signature_algorithm": "ecdsa-with-SHA256",
        "issuer": tlv_dn(cert[3]),
        "not_before": validity(cert[4], False),
        "not_before_matter_epoch_s": cert[4],
        "not_after": validity(cert[5], True),
        "not_after_matter_epoch_s": cert[5],
        "subject": tlv_dn(cert[6]),
        "public_key": cert[9].hex(),
        "basic_constraints": None if basic is None else {"is_ca": basic.get(1, False), "path_len": basic.get(2)},
        "key_usage": [name for bit, name in KEY_USAGE_BITS if usage_flags & bit],
        "extended_key_usage": [KEY_PURPOSES[p] for p in extensions.get(3, [])],
        "subject_key_identifier": extensions[4].hex() if 4 in extensions else None,
        "authority_key_identifier": extensions[5].hex() if 5 in extensions else None,
    }


def certificate_pair(der, der_source, tlv_raw, tlv_source, issuer_der_certificate):
    """Fields of one certificate in its DER and TLV forms; checks that both forms agree."""
    if der is None:
        der = convert_chip_cert_to_x509_cert(tlv_raw)
        der_source = f"convert_chip_cert_to_x509_cert({tlv_source})"
    else:
        check(convert_chip_cert_to_x509_cert(tlv_raw) == der,
              f"the SDK converts {tlv_source} to the stored {der_source} byte for byte")
    certificate, der_fields = der_certificate_fields(der, der_source)
    _, tlv_fields = tlv_certificate_fields(tlv_raw, tlv_source)
    for field, value in der_fields.items():
        if field != "source":
            check(tlv_fields[field] == value, f"{tlv_source} and {der_source} agree on {field}")
    public_key = bytes.fromhex(der_fields["public_key"])
    check(der_fields["subject_key_identifier"] == hashlib.sha1(public_key).hexdigest(),
          f"{der_source} SKI is the SHA-1 of its 65-byte public key")
    issuer = issuer_der_certificate or certificate
    issuer.public_key().verify(
        certificate.signature, certificate.tbs_certificate_bytes, ec.ECDSA(hashes.SHA256())
    )
    return certificate, {"der": der_fields, "tlv": tlv_fields}


def raw_keypair_public_key(raw, name):
    check(len(raw) == 97 and raw[0] == 0x04, f"{name} is a 97-byte P256SerializedKeypair")
    private_key = ec.derive_private_key(int.from_bytes(raw[65:], "big"), ec.SECP256R1())
    derived = private_key.public_key().public_bytes(
        serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint
    )
    check(derived == raw[:65], f"{name}: the private scalar derives the stored public key")
    return raw[:65]


def sdk_reports():
    reports = {}
    with open("sdk-runs.jsonl", encoding="utf-8") as runs:
        for line in runs:
            report = json.loads(line)
            reports[(report["storage"], report["vendor_id"], report["fabric_id"])] = report
    return reports


def served_nodes(node_file):
    """The node file as stored, and what python-matter-server 8.1.2 serves for start_listening
    right after it starts: MatterDeviceController.start() (device_controller.py:192-219) parses
    each node with dataclass_from_dict(MatterNodeData, ..., strict=True) and marks it
    unavailable, and the client handler sends the nodes through json_dumps."""
    with open(node_file, "rb") as stored_file:
        stored = orjson.loads(stored_file.read())["nodes"]
    with open(node_file, "r", encoding="utf-8") as stored_file:
        data = json_loads(stored_file.read())
    nodes = []
    for node_id_str, node_dict in data.get("nodes", {}).items():
        check(node_dict is not None, f"node {node_id_str} is not an orphan null entry")
        node = dataclass_from_dict(MatterNodeData, node_dict, strict=True)
        node.available = False
        nodes.append(node)
    served = {str(node["node_id"]): node for node in orjson.loads(json_dumps(nodes))}
    return stored, served


def derive_storage(storage, reports):
    with open(f"{storage}/chip.json", encoding="utf-8") as chip_json:
        chip_config = json.load(chip_json)
    sdk_b64 = chip_config["sdk-config"]
    sdk = {key: base64.b64decode(value, validate=True) for key, value in sdk_b64.items()}
    for key, value in sdk_b64.items():
        check(base64.b64encode(sdk[key]).decode("ascii") == value, f"{key} is padded standard base64")
    ca_list = chip_config["repl-config"]["caList"]
    check(list(ca_list) == ["1"], f"{storage} has one Certificate Authority, index 1")
    ca = "1"
    root_public_key = raw_keypair_public_key(sdk[f"ExampleOpCredsCAKey{ca}"], f"ExampleOpCredsCAKey{ca}")
    ica_public_key = raw_keypair_public_key(sdk[f"ExampleOpCredsICAKey{ca}"], f"ExampleOpCredsICAKey{ca}")

    fidx = tlv(sdk["g/fidx"])
    lkgt = tlv(sdk["g/lkgt"])
    server_info, certificates, fabrics_config = [], {}, {}
    rcac_certificate = None
    for fabric_index in fidx[1]:
        prefix = f"f/{fabric_index:x}"
        metadata = tlv(sdk[f"{prefix}/m"])
        rcac_certificate, rcac = certificate_pair(
            sdk[f"ExampleCARootCert{ca}"], f"ExampleCARootCert{ca}", sdk[f"{prefix}/r"], f"{prefix}/r", None
        )
        icac_certificate, icac = certificate_pair(
            sdk[f"ExampleCAIntermediateCert{ca}"], f"ExampleCAIntermediateCert{ca}",
            sdk[f"{prefix}/i"], f"{prefix}/i", rcac_certificate,
        )
        _, noc = certificate_pair(None, None, sdk[f"{prefix}/n"], f"{prefix}/n", icac_certificate)
        check(rcac["der"]["public_key"] == root_public_key.hex(), "the RCAC holds the Root CA key")
        check(icac["der"]["public_key"] == ica_public_key.hex(), "the ICAC holds the ICA key")
        check(icac["der"]["authority_key_identifier"] == rcac["der"]["subject_key_identifier"],
              "the ICAC AKI is the RCAC SKI")
        check(noc["der"]["authority_key_identifier"] == icac["der"]["subject_key_identifier"],
              "the NOC AKI is the ICAC SKI")
        noc_subject = dict(noc["tlv"]["subject"])
        fabric_id = int(noc_subject["matter-fabric-id"], 16)
        controller_node_id = int(noc_subject["matter-node-id"], 16)
        vendor_id = metadata[0]
        check({"fabricId": fabric_id, "vendorId": vendor_id} in ca_list[ca],
              f"caList lists Fabric {fabric_id} of vendor {vendor_id}")
        cfid = compressed_fabric_id(root_public_key, fabric_id)
        report = reports[(storage, vendor_id, fabric_id)]
        check(report["compressed_fabric_id"] == cfid, "GetCompressedFabricId() equals the HKDF")
        check(report["controller_node_id"] == controller_node_id, "the SDK's controller Node ID")
        check(report["fabric_index"] == fabric_index, "the SDK's fabric index")
        key_set = tlv(sdk[f"{prefix}/k/0"])
        operational_key = key_set[3][0][6]
        check(
            hkdf_sha256(DEFAULT_IPK_EPOCH_KEY, cfid.to_bytes(8, "big"), b"GroupKey v1.0", 16)
            == operational_key,
            f"{prefix}/k/0 holds the operational key of the default IPK",
        )
        node_file = f"{cfid}.json"
        server_info.append({
            "vendor_id": vendor_id,
            "fabric_id": fabric_id,
            "chip_fabric_index": fabric_index,
            "node_file": node_file if os.path.exists(f"{storage}/{node_file}") else None,
            "server_info": {
                "fabric_id": fabric_id,
                "compressed_fabric_id": cfid,
                "controller_node_id": controller_node_id,
            },
        })
        certificates[str(fabric_index)] = {
            "vendor_id": vendor_id,
            "fabric_id": fabric_id,
            "rcac": rcac,
            "icac": icac,
            "noc": noc,
            "ipk": {"epoch_key": DEFAULT_IPK_EPOCH_KEY.hex(), "operational_key": operational_key.hex()},
        }
        sessions = {}
        for key in sdk:
            if key.startswith(f"{prefix}/s/"):
                state = tlv(sdk[key])
                sessions[str(int(key.rsplit("/", 1)[1], 16))] = {
                    "key": key,
                    "resumption_id": state[3].hex(),
                    "shared_secret": state[4].hex(),
                    "cats": state[5].hex(),
                }
        fabrics_config[str(fabric_index)] = {
            "vendor_id": vendor_id,
            "label": metadata[1],
            "fabric_id": fabric_id,
            "controller_node_id": controller_node_id,
            "compressed_fabric_id": cfid,
            "group_key_set_0": {
                "policy": key_set[1],
                "key_count": key_set[2],
                "keys": [
                    {"start_time": k[4], "hash": k[5], "key": k[6].hex()} for k in key_set[3][: key_set[2]]
                ],
            },
            "session_resumptions": sessions,
        }

    links = []
    for key in sdk:
        if key.startswith("g/s/"):
            link = tlv(sdk[key])
            check(base64.b64decode(key[4:], validate=True) == bytes.fromhex(
                fabrics_config[str(link[1])]["session_resumptions"][str(link[2])]["resumption_id"]),
                f"{key} names the resumption ID of the state it links to")
            links.append({"key": key, "fabric_index": link[1], "node_id": link[2]})
    chip_config_expected = {
        "sdk_config_keys": list(sdk_b64),
        "repl_config": chip_config["repl-config"],
        "fabric_index_list": {"next_fabric_index": fidx[0], "fabric_indices": list(fidx[1])},
        "last_known_good_time_epoch_s": lkgt[0],
        "ca_credential_sets": {
            ca: {
                "root_ca_public_key": root_public_key.hex(),
                "ica_public_key": ica_public_key.hex(),
                "rcac_id": int(dict(tlv(sdk[f"f/{fidx[1][0]:x}/r"])[6])[20]),
                "icac_id": int(dict(tlv(sdk[f"f/{fidx[1][0]:x}/i"])[6])[19]),
            }
        },
        "fabrics": fabrics_config,
        "session_resumption_index": [
            {"fabric_index": e[1], "node_id": e[2]} for e in tlv(sdk["g/sri"])
        ] if "g/sri" in sdk else [],
        "session_resumption_links": links,
    }

    stored, nodes = {}, {}
    for entry in server_info:
        if entry["node_file"] is not None:
            node_file = f"{storage}/{entry['node_file']}"
            stored, nodes = served_nodes(node_file)
            if os.path.exists(f"{node_file}.backup"):
                _, backup_nodes = served_nodes(f"{node_file}.backup")
                check(backup_nodes == nodes,
                      f"python-matter-server serves the nodes of {node_file}.backup as the main file's")
    return server_info, certificates, chip_config_expected, stored, nodes


def base64_octets(value):
    try:
        return base64.b64decode(value, validate=True) if isinstance(value, str) else None
    except ValueError:
        return None


def check_coverage(nodes):
    """Checks that storage-ha's node file, as stored, holds every case that ticket 32 lists."""
    plug, sensor, bridge = nodes["5"], nodes["6"], nodes["7"]
    a5, a6, a7 = plug["attributes"], sensor["attributes"], bridge["attributes"]
    above = 2**63
    other_fabric = [f for f in a5["0/62/1"] if f["254"] != 1][0]
    check(a6["0/53/4"] > above and a6["0/53/7"][0]["0"] > above, "u64 above 2^63 in 0/53/4 and 0/53/7")
    check(other_fabric["3"] > above and other_fabric["4"] > above, "u64 above 2^63 in 0/62/1 fields 3, 4")
    check(a6["1/1026/1"] < 0 and a6["0/53/7"][0]["6"] < 0 and a6["0/53/7"][0]["7"] < 0, "negatives")
    check(a5["0/49/7"] is None and a5["0/60/1"] is None and a7["3/1026/0"] is None, "nulls")
    for attribute in (319422472, 319422474, 319422475):
        check(isinstance(a5[f"1/319486977/{attribute}"], float), f"modeled Eve float32 {attribute}")
    check(isinstance(a6["1/1037/0"], float) and a6["1/1037/1"] == 0.0 and isinstance(a6["1/1037/1"], float)
          and isinstance(a6["1/1037/2"], float), "1/1037 float32 values, 0.0 among them")
    check(a6["1/305462273/0"] == 0.1 and a6["1/305462273/3"] is None, "vendor double and NaN (null)")
    check(isinstance(a6["1/305462273/4"], float), "unmodeled vendor float32")
    check(any(ord(c) > 127 for c in a5["0/40/5"]), "non-ASCII UTF-8 string")
    octets = [
        a5["0/49/1"][0]["0"], a5["0/49/6"], a6["0/49/1"][0]["0"], a6["0/49/6"],
        a5["0/51/0"][0]["4"], *a5["0/51/0"][0]["5"], *a5["0/51/0"][0]["6"], a6["0/51/0"][0]["4"],
        a6["0/53/5"], a5["0/62/0"][0]["1"], a5["0/62/0"][0]["2"], a5["0/62/1"][0]["1"], *a5["0/62/4"],
    ]
    check(all(base64_octets(v) is not None for v in octets), "octet strings are padded standard base64")
    check({len(v) - len(v.rstrip("=")) for v in octets} == {0, 1, 2}, "zero, one, and two '='")
    check(any("+" in v for v in octets) and any("/" in v for v in octets), "'+' and '/'")
    check(a5["0/31/0"][1] == {"254": 2} and a5["0/62/0"][1] == {"254": 2}, "other-Fabric entries")
    check(a5["0/40/19"] is not None and "254" in a5["0/62/1"][0], "structs, tag 254 among the keys")
    check("0/51/0" in a5 and a6["0/56/0"] == 784111777000000, "0/51/0 and raw Matter epoch 0/56/0")
    check(a5["1/6/16387"] == {"TLVValue": None, "Reason": "InteractionModelError: UnsupportedAttribute (0x86)"},
          "an error marker")
    for node in (plug, sensor, bridge):
        endpoints = {path.split("/")[0] for path in node["attributes"]}
        for endpoint in endpoints:
            for attribute in range(4):
                check(f"{endpoint}/29/{attribute}" in node["attributes"],
                      f"node {node['node_id']} endpoint {endpoint} has Descriptor 29/{attribute}")
    check(bridge["is_bridge"] and a7["0/29/3"] == [1, 2, 3], "a bridge with three endpoints")
    check([None, 6, None] in plug["attribute_subscriptions"], "a wildcard attribute subscription")
    stamps = [n[f] for n in (plug, sensor, bridge) for f in ("date_commissioned", "last_interview")]
    check(any("." in s for s in stamps) and any("." not in s for s in stamps),
          "timestamps with and without a fraction")


def write_json(path, value):
    with open(path, "w", encoding="utf-8") as out:
        out.write(json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def main():
    reports = sdk_reports()
    server_info, certificates, chip_config, stored, nodes = {}, {}, {}, {}, {}
    for storage in STORAGES:
        (server_info[storage], certificates[storage], chip_config[storage], stored[storage],
         nodes[storage]) = derive_storage(storage, reports)
    check_coverage(stored["storage-ha"])
    for storage in STORAGES:
        for node_id, node in stored[storage].items():
            for field, value in node.items():
                if nodes[storage][node_id][field] != value:
                    print(f"{storage} node {node_id}: stored {field} differs from served", flush=True)
            for path, value in node["attributes"].items():
                if nodes[storage][node_id]["attributes"][path] != value:
                    print(f"{storage} node {node_id} {path}: stored {json.dumps(value)}, served "
                          f"{json.dumps(nodes[storage][node_id]['attributes'][path])}", flush=True)
    os.makedirs("expected", exist_ok=True)
    write_json("expected/server-info.json", server_info)
    write_json("expected/fabric-certificates.json", certificates)
    write_json("expected/chip-config.json", chip_config)
    write_json("expected/nodes.json", nodes)
    for storage in STORAGES:
        for entry in server_info[storage]:
            print(storage, json.dumps(entry, sort_keys=True))
    print("all cross-checks passed", flush=True)
    os._exit(0)  # see gen_nodes.py: skip the native library's static destructors


if __name__ == "__main__":
    main()
