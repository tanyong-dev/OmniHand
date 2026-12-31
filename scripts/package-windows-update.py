#!/usr/bin/env python3
"""Create a signed release directory, without credentials or networking."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
KEY = Path(os.environ.get("OMNIHAND_SIGNING_KEY", "~/.config/omnihand/windows-release.pem")).expanduser()


def openssl(*args):
    return subprocess.check_output(["openssl", *args])


def package(include_mac=False):
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or any(
        int(s) > 65535 or str(int(s)) != s for s in version.split(".")
    ):
        raise ValueError("Expected a numeric release version")
    if not KEY.is_file() or KEY.stat().st_mode & 0o077:
        raise ValueError("Provide a private signing key readable only by its owner")
    public = openssl("pkey", "-in", KEY, "-pubout", "-outform", "DER")
    pinned = (ROOT / "platform/windows/release-public.hex").read_text().strip()
    if public.hex() != "302a300506032b6570032100" + pinned:
        raise ValueError("Unexpected signing key")
    exe = ROOT / "target/x86_64-pc-windows-gnu/release/device-desk.exe"
    data = exe.read_bytes()
    if not (data.startswith(b"MZ") and 0 < len(data) <= 64 * 1024 * 1024
            and f'version="{version}.0"'.encode() in data and pinned.encode() in data):
        raise ValueError("Rebuild the Windows release with the current version and public key")
    if os.fsencode(Path.home()) + b"/" in data:
        raise ValueError("Rebuild with scripts/build-windows.sh to remap local paths")
    output = ROOT / "dist" / ("omnihand-site-" + version)
    release = output / "updates" / version
    previous = release / "device-desk.exe"
    if previous.exists() and previous.read_bytes() != data:
        raise ValueError("A different executable is already packaged for this version")
    digest = hashlib.sha256(data).hexdigest()
    msg = json.dumps(dict(product="omnihand-windows-x64", version=version,
                          size=len(data), sha256=digest), separators=(",", ":"))
    with tempfile.TemporaryDirectory() as folder:
        tmp = Path(folder) / "manifest"
        tmp.write_bytes(msg.encode())
        signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", KEY, "-in", tmp)
    release.mkdir(parents=True, exist_ok=True)
    (release / "device-desk.exe").write_bytes(data)
    checksums = f"{digest}  device-desk.exe\n"
    mac_url = "https://github.com/tanyong-dev/OmniHand/releases/latest"
    if include_mac:
        name = f"OmniHand-{version}-Mac-arm64.zip"
        mac = ROOT / "dist" / f"OmniHand-{version}" / name
        with zipfile.ZipFile(mac) as archive:
            info = plistlib.loads(archive.read("OmniHand.app/Contents/Info.plist"))
            if info["CFBundleShortVersionString"] != version or archive.testzip() is not None:
                raise ValueError("Invalid Mac package or version")
        dest = release / name
        if dest.exists() and dest.read_bytes() != mac.read_bytes():
            raise ValueError("A different Mac archive is already packaged for this version")
        shutil.copyfile(mac, dest)
        checksums += f"{hashlib.sha256(dest.read_bytes()).hexdigest()}  {name}\n"
        mac_url = f"/updates/{version}/{name}"
    (release / "SHA256SUMS").write_text(checksums)
    (release.parent / "windows-x64.json").write_text(
        json.dumps(dict(release=msg, signature=signature.hex())) + "\n")
    for asset in ["mark.svg", "control.svg"]:
        shutil.copyfile(ROOT / "docs/assets" / asset, output / asset)
    html = (ROOT / "site/index.html").read_text()
    (output / "index.html").write_text(html.replace("@VERSION@", version).replace("@MAC_URL@", mac_url)
        .replace("@SIZE@", f"{len(data)/1e6:.1f}").replace("@SHA@", digest))
    print(output, digest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--include-mac", action="store_true", help="Mirror the versioned Mac ZIP from dist")
    package(parser.parse_args().include_mac)
