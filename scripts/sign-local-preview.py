"""Sign the local macOS Preview build. Never use this identity for distribution."""

import argparse
import os
from pathlib import Path
import plistlib
import re
import secrets
import subprocess
import tempfile

IDENTIFIER = "sh.instabox.bridge.preview"
NAME = "InstaADE Local Preview"
KEYCHAIN = Path.home() / "Library/Keychains/login.keychain-db"
BUNDLE = Path(__file__).resolve().parents[1] / "src-tauri/target/debug/bundle/macos/InstaADE Preview.app"
SECURITY = "/usr/bin/security"
CODESIGN = "/usr/bin/codesign"
OPENSSL = "/usr/bin/openssl"


def identity():
    # Include local identities that aren't trusted for distribution. Verify
    # the exact leaf below without adding a trust anchor.
    output = subprocess.check_output(
        [SECURITY, "find-identity", "-p", "codesigning", KEYCHAIN], text=True
    )
    matches = set(re.findall(r'([a-fA-F0-9]{40}) "' + re.escape(NAME) + '"', output))
    if len(matches) > 1:
        raise SystemExit(f"Multiple identities named {NAME}. Refusing to guess.")
    return next(iter(matches), None)


def initialize():
    # Private temporary directory, owner-only files. No trust settings, CA,
    # search-list changes, or updates to existing Keychain items.
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="instaade-local-signing-") as work:
        def run(*args, **kwargs):
            subprocess.run(args, cwd=work, check=True, **kwargs)

        run(OPENSSL, "req", "-batch", "-new", "-newkey", "rsa:3072", "-nodes",
            "-x509", "-sha256", "-days", "3650", "-subj", f"/CN={NAME}",
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-addext", "keyUsage=critical,digitalSignature",
            "-addext", "extendedKeyUsage=critical,codeSigning",
            "-keyout", "local.key", "-out", "local.crt")
        # A one-use passphrase for the transfer, unrelated to the user's password.
        transfer = secrets.token_urlsafe(32)
        run(OPENSSL, "pkcs12", "-export", "-in", "local.crt", "-inkey", "local.key",
            "-out", "local.p12", "-passout", "stdin", input=(transfer + "\n").encode())
        try:
            run(SECURITY, "import", "local.p12", "-k", KEYCHAIN, "-x", "-P", transfer, "-T", CODESIGN)
        except subprocess.CalledProcessError:
            raise SystemExit("Unable to import the local signing identity.") from None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--init", action="store_true",
                        help="create the local identity once in your login keychain if absent")
    args = parser.parse_args()
    if not KEYCHAIN.is_file() or os.geteuid() == 0:
        raise SystemExit("Run as the developer with a login keychain.")
    if BUNDLE.resolve() != BUNDLE or any(p.is_symlink() for p in BUNDLE.rglob("*")):
        raise SystemExit("Refusing a linked Preview build.")
    with (BUNDLE / "Contents/Info.plist").open("rb") as f:
        info = plistlib.load(f)
    if (info.get("CFBundleIdentifier") != IDENTIFIER or
            info.get("CFBundleExecutable") != "instabox-bridge-preview"):
        raise SystemExit("This build is not InstaADE Preview.")
    fingerprint = identity()
    if not fingerprint and args.init:
        initialize()
        fingerprint = identity()
    if not fingerprint:
        raise SystemExit("No local Preview identity. Run with --init on first setup.")
    requirement = f'identifier "{IDENTIFIER}" and certificate leaf = H"{fingerprint}"'
    subprocess.run([CODESIGN, "--force", "--keychain", KEYCHAIN, "--sign", fingerprint,
                    "--identifier", IDENTIFIER, "--timestamp=none", BUNDLE], check=True)
    subprocess.run([CODESIGN, "--verify", "--strict", "--deep", "-R", "=" + requirement, BUNDLE], check=True)
    dr = subprocess.check_output([CODESIGN, "-d", "-r-", BUNDLE], text=True)
    if dr.strip().lower() != ("designated => " + requirement).lower():
        raise SystemExit("The signed app lacks the expected stable designated requirement.")
    print(dr.strip())


if __name__ == "__main__":
    main()
