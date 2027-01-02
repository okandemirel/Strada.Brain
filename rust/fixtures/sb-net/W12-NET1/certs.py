"""The certificates of `record-tls.ts`, made for one run. `sb-net/tests/w12_net1_tls.rs` makes the
same ones with rcgen."""

import datetime
import sys

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

OUT = sys.argv[1]
NOW = datetime.datetime.now(datetime.timezone.utc)
DAY = datetime.timedelta(days=1)
TIMES = {"valid": (NOW - DAY, NOW + 2 * DAY), "expired": (NOW - 3 * DAY, NOW - DAY), "future": (NOW + DAY, NOW + 3 * DAY)}


def name(text):
    return x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, text)])


def make(text, issuer=None, ca=False, when="valid", san="localhost", purpose=ExtendedKeyUsageOID.SERVER_AUTH):
    """A certificate and its key, issued by `issuer` or by itself."""
    key = ec.generate_private_key(ec.SECP256R1())
    subject = name(text)
    builder = (
        x509.CertificateBuilder()
        .subject_name(subject)
        .issuer_name(issuer[0].subject if issuer else subject)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(TIMES[when][0])
        .not_valid_after(TIMES[when][1])
        .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True)
    )
    if not ca or san is not None and issuer is None and text.startswith("leaf"):
        builder = builder.add_extension(x509.SubjectAlternativeName([x509.DNSName(san)]), critical=False)
        builder = builder.add_extension(x509.ExtendedKeyUsage([purpose]), critical=False)
    return builder.sign(issuer[1] if issuer else key, hashes.SHA256()), key


def pem(certificate):
    return certificate.public_bytes(serialization.Encoding.PEM)


def server(label, leaf, *sent):
    with open(f"{OUT}/{label}.chain.pem", "wb") as file:
        file.write(b"".join(pem(c[0]) for c in (leaf, *sent)))
    with open(f"{OUT}/{label}.key", "wb") as file:
        file.write(leaf[1].private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))


trusted = make("trusted root", ca=True)
trusted_inter = make("trusted intermediate", trusted, ca=True)
unknown = make("unknown root", ca=True)
unknown_inter = make("unknown intermediate", unknown, ca=True)
old_inter = make("old intermediate", trusted, ca=True, when="expired")
old_root = make("old root", ca=True, when="expired")
impostor = make("trusted root", ca=True)

server("good", make("leaf", trusted))
server("good-intermediate", make("leaf", trusted_inter), trusted_inter)
server("self-signed", make("leaf"))
server("self-signed-ca", make("leaf", ca=True))
server("root-in-chain", make("leaf", unknown), unknown)
server("root-and-intermediate", make("leaf", unknown_inter), unknown_inter, unknown)
server("no-root", make("leaf", unknown_inter), unknown_inter)
server("leaf-only", make("leaf", unknown))
server("intermediate-missing", make("leaf", trusted_inter))
server("expired", make("leaf", trusted, when="expired"))
server("expired-self-signed", make("leaf", when="expired"))
server("expired-unknown", make("leaf", unknown, when="expired"))
server("expired-intermediate", make("leaf", old_inter), old_inter)
server("expired-root-sent", make("leaf", old_root), old_root)
server("not-yet-valid", make("leaf", trusted, when="future"))
server("not-yet-valid-self-signed", make("leaf", when="future"))
server("wrong-name", make("leaf", trusted, san="wrong.test"))
server("wrong-name-self-signed", make("leaf", san="wrong.test"))
server("wrong-name-unknown", make("leaf", unknown, san="wrong.test"))
server("impostor", make("leaf", impostor))
server("impostor-sent", make("leaf", impostor), impostor)
server("client-purpose", make("leaf", trusted, purpose=ExtendedKeyUsageOID.CLIENT_AUTH))
own = make("leaf")
server("trusted-self-signed", own)
own_ca = make("leaf own authority", ca=True, san="localhost")
server("trusted-self-signed-ca", own_ca)
server("revoked", make("leaf", trusted))

with open(f"{OUT}/trusted.pem", "wb") as file:
    file.write(pem(trusted[0]) + pem(own[0]) + pem(own_ca[0]))
