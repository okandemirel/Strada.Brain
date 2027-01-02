"""The certificates of `trust.ts`, which names them on standard input, made for one run.
`sb-net/tests/w12_net1_trust.rs` makes the same ones with rcgen."""

import datetime
import ipaddress
import json
import sys

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

OUT = sys.argv[1]
SPEC = json.load(sys.stdin)
NOW = datetime.datetime.now(datetime.timezone.utc)
DAY = datetime.timedelta(days=1)
TIMES = {"valid": (-1, 2), "expired": (-3, -1), "future": (1, 3)}
made = {}


def alternative(text):
    kind, value = text.split(":", 1)
    if kind == "IP":
        return x509.IPAddress(ipaddress.ip_address(value))
    return {"DNS": x509.DNSName, "URI": x509.UniformResourceIdentifier, "email": x509.RFC822Name}[kind](value)


for name, want in SPEC["certificates"].items():
    key = made[want["key"]][1] if "key" in want else ec.generate_private_key(ec.SECP256R1())
    cn = want["cn"]
    subject = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, cn) if cn else x509.NameAttribute(NameOID.ORGANIZATION_NAME, "invented")])
    issuer = made[want["issuer"]] if "issuer" in want else None
    start, end = TIMES[want.get("time", "valid")]
    ca = want.get("ca", False)
    builder = (
        x509.CertificateBuilder()
        .subject_name(subject)
        .issuer_name(issuer[0].subject if issuer else subject)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(NOW + start * DAY)
        .not_valid_after(NOW + end * DAY)
        .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True)
    )
    if want.get("san"):
        builder = builder.add_extension(x509.SubjectAlternativeName([alternative(a) for a in want["san"]]), critical=False)
    if not ca:
        builder = builder.add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
    made[name] = (builder.sign(issuer[1] if issuer else key, hashes.SHA256()), key)


def pem(names):
    return b"".join(made[name][0].public_bytes(serialization.Encoding.PEM) for name in names)


for index, case in enumerate(SPEC["cases"]):
    with open(f"{OUT}/{index}.pem", "wb") as file:
        file.write(pem(case["sends"]))
    with open(f"{OUT}/{index}.key", "wb") as file:
        file.write(made[case["sends"][0]][1].private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
with open(f"{OUT}/trusted.pem", "wb") as file:
    file.write(pem(SPEC["trusted"]))
