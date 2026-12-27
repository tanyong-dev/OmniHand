"""Check local artifacts without installing or executing them."""
import hashlib
from pathlib import Path
import sys
import zipfile

root = Path(sys.argv[1])


def require(condition, reason):
    if not condition:
        raise SystemExit(reason)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def contents(path):
    with zipfile.ZipFile(path) as archive:
        files = archive.namelist()
        require(len(files) == len(set(files)), "duplicate entries")
        for name in files:
            p = Path(name)
            require(not p.is_absolute() and ".." not in p.parts and
                    not any(part == ".DS_Store" or part.startswith("._") for part in p.parts),
                    f"unexpected package entry: {name}")
        require(archive.testzip() is None, "archive CRC failure")
        return {name: archive.read(name) for name in files if not name.endswith("/")}


mac, = root.glob("OmniHand-*-Mac-arm64.zip")
browser, = root.glob("Browser-*-Windows-x64.zip")
win = root / "device-desk.exe"
for path, budget in [(win, 15_000_000), (mac, 25_000_000)]:
    size = path.stat().st_size
    require(0 < size <= budget, f"{path.name} exceeds size budget or empty")
    print(path.name, size, "/", budget, "bytes")
core = contents(mac)
prefix = "OmniHand.app/Contents/"
require(set(core) == {prefix + x for x in ("MacOS/DeviceLab", "MacOS/device-lab",
        "Resources/DeviceLab.icns", "Info.plist", "_CodeSignature/CodeResources")},
        "unexpected macOS bundle layout")
ext = contents(browser)
manifest = "device-lab.browser/extension.toml"
exe = "device-lab.browser/browser.exe"
require(set(ext) == {manifest, exe, "stage-browser.ps1"}, "unexpected extension contents")
require(digest(ext[manifest]) == (root / "manifest.sha256").read_text().split()[0],
        "wrong manifest checksum")
require(f'sha256 = "{digest(ext[exe])}"' in ext[manifest].decode(), "wrong executable checksum")
require(ext[exe] not in win.read_bytes(), "browser binary embedded in Windows host")
print("PASS core budgets, archive layout, metadata and extension checksums")
