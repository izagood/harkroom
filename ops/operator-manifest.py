#!/usr/bin/env python3
"""Build, sign and verify `operator-manifest.json` — the list `harkroom-operator-rs update` trusts.

  operator-manifest.py build  --version X.Y.Z --out operator-manifest.json FILE...
      FILE is harkroom-operator-rs-<platform> or harkroom-runner-rs-<platform>; every platform needs both
      (the operator replaces the runner beside it in the same step, so a manifest without it is refused there).
  operator-manifest.py sign   --pubkey-file F --manifest M --out M.sig     (key: env HARKROOM_UPDATE_SIGNING_KEY)
  operator-manifest.py verify --pubkey-file F --manifest M --sig M.sig [--dir DIR]

The signature is a raw ed25519 signature (64 bytes, base64) over the manifest file's bytes — not an SSHSIG
envelope. The operator verifies it with the public key baked into its build (`HARKROOM_UPDATE_PUBKEY`).

The signing key is an unencrypted OpenSSH ed25519 private key, taken from the environment only: it is never an
argument, never written to disk, and handed to `openssl` on stdin. `sign` refuses a key whose public half is not
the one in `--pubkey-file`, and checks its own signature before writing it. Nothing here prints key material;
errors are fixed sentences.

Needs python3 (standard library only) and OpenSSL 3 (`openssl`, or the path in env OPENSSL).
"""
import argparse
import base64
import binascii
import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import tempfile

KEY_ENV = "HARKROOM_UPDATE_SIGNING_KEY"
PLATFORMS = ("linux-x86_64", "linux-aarch64")
# File name prefix -> the manifest's `role`.
ROLES = (("harkroom-operator-rs-", "operator"), ("harkroom-runner-rs-", "runner"))
# DER heads for an ed25519 key: PKCS#8 private (then the 32-byte seed) and SubjectPublicKeyInfo (then the 32-byte key).
PKCS8_HEAD = bytes.fromhex("302e020100300506032b657004220420")
SPKI_HEAD = bytes.fromhex("302a300506032b6570032100")
MAX_MANIFEST_BYTES = 64 * 1024


class Refuse(Exception):
    pass


def pem(label, der):
    body = base64.encodebytes(der).decode()
    return f"-----BEGIN {label}-----\n{body}-----END {label}-----\n".encode()


def read_pubkey(path):
    try:
        with open(path, "rb") as f:
            text = f.read(1024).decode("ascii").strip()
        key = base64.b64decode(text, validate=True)
    except (OSError, ValueError, binascii.Error):
        raise Refuse("cannot read the public key file") from None
    if len(key) != 32:
        raise Refuse("the public key is not 32 bytes")
    return key


def openssh_seed(text):
    """The 32-byte seed and public key of an unencrypted OpenSSH ed25519 private key."""
    m = re.search(
        r"-----BEGIN OPENSSH PRIVATE KEY-----(.*?)-----END OPENSSH PRIVATE KEY-----", text, re.S
    )
    if not m:
        raise Refuse("the signing key is not an OpenSSH private key")
    try:
        blob = base64.b64decode("".join(m.group(1).split()), validate=True)
    except (ValueError, binascii.Error):
        raise Refuse("the signing key is not an OpenSSH private key") from None
    magic = b"openssh-key-v1\x00"
    if not blob.startswith(magic):
        raise Refuse("the signing key is not an OpenSSH private key")
    pos = len(magic)

    def take(n):
        nonlocal pos, data
        if n < 0 or pos + n > len(data):
            raise Refuse("the signing key is truncated")
        out = data[pos : pos + n]
        pos += n
        return out

    def string():
        return take(struct.unpack(">I", take(4))[0])

    data = blob
    cipher, kdf, _kdf_options = string(), string(), string()
    if cipher != b"none" or kdf != b"none":
        raise Refuse("the signing key is passphrase-protected")
    if struct.unpack(">I", take(4))[0] != 1:
        raise Refuse("the signing key file holds more than one key")
    string()  # public key blob
    data, pos = string(), 0
    check1, check2 = take(4), take(4)
    if check1 != check2:
        raise Refuse("the signing key is damaged")
    if string() != b"ssh-ed25519":
        raise Refuse("the signing key is not ed25519")
    public, private = string(), string()
    if len(public) != 32 or len(private) != 64 or private[32:] != public:
        raise Refuse("the signing key is damaged")
    return private[:32], public


def openssl(args, stdin):
    exe = os.environ.get("OPENSSL") or "openssl"
    try:
        # Output is captured and dropped: openssl's own messages never reach the log.
        # The child does not inherit the key: it gets what it needs on stdin only.
        env = {k: v for k, v in os.environ.items() if k != KEY_ENV}
        return subprocess.run(
            [exe, *args], input=stdin, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False, env=env
        ).returncode
    except OSError:
        raise Refuse("cannot run openssl") from None


def signature_ok(pubkey, manifest_path, sig):
    """True when `sig` (64 raw bytes) is an ed25519 signature of the file's bytes under `pubkey`."""
    if len(sig) != 64:
        return False
    with tempfile.TemporaryDirectory() as tmp:
        sig_path = os.path.join(tmp, "sig")
        with open(sig_path, "wb") as f:
            f.write(sig)
        code = openssl(
            ["pkeyutl", "-verify", "-pubin", "-inkey", "/dev/stdin", "-rawin",
             "-in", manifest_path, "-sigfile", sig_path],
            pem("PUBLIC KEY", SPKI_HEAD + pubkey),
        )
    return code == 0


def read_manifest(path):
    try:
        with open(path, "rb") as f:
            data = f.read(MAX_MANIFEST_BYTES + 1)
    except OSError:
        raise Refuse("cannot read the manifest") from None
    if not data or len(data) > MAX_MANIFEST_BYTES:
        raise Refuse("the manifest is empty or too large")
    return data


def read_sig(path):
    try:
        with open(path, "rb") as f:
            return base64.b64decode(f.read(1024).decode("ascii").strip(), validate=True)
    except (OSError, ValueError, binascii.Error):
        raise Refuse("cannot read the signature") from None


def sha256_of(path):
    h = hashlib.sha256()
    size = 0
    try:
        with open(path, "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                h.update(chunk)
                size += len(chunk)
    except OSError:
        raise Refuse(f"cannot read {os.path.basename(path)}") from None
    return size, h.hexdigest()


def cmd_build(a):
    if not re.fullmatch(r"\d{1,9}\.\d{1,9}\.\d{1,9}", a.version):
        raise Refuse("the version must be X.Y.Z")
    files = []
    for path in a.files:
        name = os.path.basename(path)
        role, platform = next(
            ((r, name[len(prefix) :]) for prefix, r in ROLES if name.startswith(prefix)), ("", "")
        )
        if platform not in PLATFORMS:
            raise Refuse(f"unexpected file name: {name}")
        if any(f["platform"] == platform and f["role"] == role for f in files):
            raise Refuse(f"two {role} files for {platform}")
        size, digest = sha256_of(path)
        if size == 0:
            raise Refuse(f"{name} is empty")
        files.append({"platform": platform, "role": role, "name": name, "size": size, "sha256": digest})
    missing = [
        f"{p} ({r})"
        for p in PLATFORMS
        for _, r in ROLES
        if not any(f["platform"] == p and f["role"] == r for f in files)
    ]
    if missing:
        raise Refuse("no file for " + ", ".join(missing))
    files.sort(key=lambda f: (f["platform"], f["role"]))
    body = json.dumps({"version": a.version, "files": files}, indent=2, sort_keys=True) + "\n"
    with open(a.out, "w", encoding="ascii", newline="\n") as f:
        f.write(body)
    print(f"wrote {os.path.basename(a.out)} for {a.version}: " + ", ".join(f["name"] for f in files))


def cmd_sign(a):
    pubkey = read_pubkey(a.pubkey_file)
    read_manifest(a.manifest)
    key_text = os.environ.get(KEY_ENV, "")
    if not key_text.strip():
        raise Refuse(f"{KEY_ENV} is not set")
    seed, public = openssh_seed(key_text)
    if public != pubkey:
        raise Refuse("the signing key does not match the public key baked into the operator")
    with tempfile.TemporaryDirectory() as tmp:
        raw_path = os.path.join(tmp, "sig")
        code = openssl(
            ["pkeyutl", "-sign", "-inkey", "/dev/stdin", "-rawin", "-in", a.manifest, "-out", raw_path],
            pem("PRIVATE KEY", PKCS8_HEAD + seed),
        )
        if code != 0:
            raise Refuse("openssl could not sign (OpenSSL 3 is required)")
        with open(raw_path, "rb") as f:
            sig = f.read()
    if not signature_ok(pubkey, a.manifest, sig):
        raise Refuse("the fresh signature does not verify")
    with open(a.out, "w", encoding="ascii", newline="\n") as f:
        f.write(base64.b64encode(sig).decode() + "\n")
    print(f"signed {os.path.basename(a.manifest)}")


def cmd_verify(a):
    pubkey = read_pubkey(a.pubkey_file)
    data = read_manifest(a.manifest)
    if not signature_ok(pubkey, a.manifest, read_sig(a.sig)):
        raise Refuse("the manifest signature does not verify")
    print(f"signature ok: {os.path.basename(a.manifest)}")
    if a.dir is None:
        return
    try:
        files = json.loads(data)["files"]
        entries = [(str(f["name"]), int(f["size"]), str(f["sha256"])) for f in files]
    except (ValueError, KeyError, TypeError):
        raise Refuse("the manifest is not the expected JSON") from None
    if not entries:
        raise Refuse("the manifest lists no files")
    for name, size, digest in entries:
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}", name) or ".." in name:
            raise Refuse("a manifest file name is not a plain name")
        if sha256_of(os.path.join(a.dir, name)) != (size, digest.lower()):
            raise Refuse(f"{name} does not match the manifest")
        print(f"file ok: {name}")


def main(argv):
    p = argparse.ArgumentParser(prog="operator-manifest.py")
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build")
    b.add_argument("--version", required=True)
    b.add_argument("--out", required=True)
    b.add_argument("files", nargs="+")
    b.set_defaults(fn=cmd_build)
    s = sub.add_parser("sign")
    s.add_argument("--pubkey-file", required=True)
    s.add_argument("--manifest", required=True)
    s.add_argument("--out", required=True)
    s.set_defaults(fn=cmd_sign)
    v = sub.add_parser("verify")
    v.add_argument("--pubkey-file", required=True)
    v.add_argument("--manifest", required=True)
    v.add_argument("--sig", required=True)
    v.add_argument("--dir")
    v.set_defaults(fn=cmd_verify)
    a = p.parse_args(argv)
    try:
        a.fn(a)
    except Refuse as e:
        print(f"operator-manifest: {e}", file=sys.stderr)
        return 1
    except Exception:  # noqa: BLE001 — no traceback: a frame could carry key material
        print("operator-manifest: unexpected failure", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
