#!/usr/bin/env python3
"""Downloads a libdbspec release's library and bundle and checks them against its SHA256SUMS (ADR-0003).

    scripts/fetch-release.py DEST [--tag vX.Y.Z] [--platform PLATFORM] [--no-bundle]

PLATFORM: linux-x64, windows-x64 or macos-arm64 (since v0.5.0); default: this computer's.

Without --tag, the tag the libdbspec checkout this script lives in is on (a consumer's submodule); a checkout that
is not exactly on a release tag is an error (exit 3), so the consumer can fall back to building from source.

DEST receives the library (libdbspec.so, libdbspec.dylib, or dbspec.dll and libdbspec.dll.a), db-specs.json, and in
DEST/licenses libdbspec's and database-specs' licence texts; the archives' BUILD-INFO.txt files go to DEST/licenses as well.
Set GITHUB_TOKEN for higher rate limits. Python standard library only.
"""

import argparse
import hashlib
import io
import os
import platform
import subprocess
import sys
import tarfile
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

REPOSITORY = "aurora/libdbspec"
root = Path(__file__).resolve().parent.parent


def host_platform() -> str:
    system = "linux" if sys.platform.startswith("linux") else sys.platform
    machine = {"amd64": "x86_64", "aarch64": "arm64"}.get(platform.machine().lower(), platform.machine().lower())
    found = {("linux", "x86_64"): "linux-x64", ("win32", "x86_64"): "windows-x64",
             ("darwin", "arm64"): "macos-arm64"}.get((system, machine))
    return found or sys.exit(f"no prebuilt library for {system} on {machine}; build libdbspec from source")


def current_tag() -> str:
    try:
        return subprocess.run(["git", "describe", "--tags", "--exact-match", "--match", "v*"], cwd=root,
                              check=True, capture_output=True, text=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        print(f"{root} is not on a release tag: build libdbspec from source, or pass --tag", file=sys.stderr)
        sys.exit(3)


def download(url: str, missing: str) -> bytes:
    """The bytes at url; exits with `missing` on 404 and with a short message on other failures."""
    request = urllib.request.Request(url, headers={"User-Agent": "libdbspec-fetch-release"})
    token = os.environ.get("GITHUB_TOKEN")
    if token and url.startswith("https://github.com/"):
        request.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return response.read()
    except urllib.error.HTTPError as e:
        if e.code == 404:
            sys.exit(f"{missing} ({url}: 404)")
        hint = "; set GITHUB_TOKEN if this is GitHub's rate limit" if e.code in (403, 429) else ""
        sys.exit(f"{url}: HTTP {e.code} {e.reason}{hint}")
    except (urllib.error.URLError, OSError) as e:
        reason = getattr(e, "reason", e)
        sys.exit(f"{url}: {reason}")


def members(name: str, data: bytes) -> dict[str, bytes]:
    """Files of an archive by their path below the top folder."""
    found = {}
    if name.endswith(".zip"):
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            for info in z.infolist():
                if not info.is_dir():
                    found[info.filename.split("/", 1)[1]] = z.read(info)
    else:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
            for info in tar.getmembers():
                if info.isfile():
                    found[info.name.split("/", 1)[1]] = tar.extractfile(info).read()
    return found


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("dest", type=Path)
    parser.add_argument("--tag")
    parser.add_argument("--platform", choices=["linux-x64", "windows-x64", "macos-arm64"])
    parser.add_argument("--no-bundle", action="store_true")
    parser.add_argument("--base-url", help="where the assets are (default: the GitHub release of the tag)")
    args = parser.parse_args()

    tag = args.tag or current_tag()
    if not tag.startswith("v"):
        sys.exit(f"{tag!r} is not a release tag (vX.Y.Z)")
    version = tag[1:]
    target = args.platform or host_platform()
    base = (args.base_url or f"https://github.com/{REPOSITORY}/releases/download/{tag}").rstrip("/")

    sums = {}
    missing = (f"no release {tag}: the tag does not exist, or its release workflow has not published yet"
               if not args.base_url else f"no SHA256SUMS at {base}")
    for line in download(f"{base}/SHA256SUMS", missing).decode().splitlines():
        digest, name = line.split(maxsplit=1)
        sums[name.lstrip("*")] = digest

    library = f"dbspec-{version}-{target}." + ("zip" if target.startswith("windows") else "tar.gz")
    assets = [library] + ([] if args.no_bundle else [f"db-specs-{version}.zip"])
    verified = {}
    for asset in assets:  # every asset is checked before anything is written
        if asset not in sums:
            sys.exit(f"{asset} is not in the release's SHA256SUMS")
        data = download(f"{base}/{asset}", f"{asset} is in SHA256SUMS but not in the release")
        if hashlib.sha256(data).hexdigest() != sums[asset]:
            sys.exit(f"{asset}: checksum mismatch, nothing installed")
        verified[asset] = data
    licenses = args.dest / "licenses"
    licenses.mkdir(parents=True, exist_ok=True)
    for asset, data in verified.items():
        files = members(asset, data)
        is_bundle = asset.startswith("db-specs-")
        for name, content in files.items():
            if name == "LICENSE":
                out = licenses / ("LICENSE-database-specs.txt" if is_bundle else "LICENSE-libdbspec.txt")
            elif name == "BUILD-INFO.txt":
                out = licenses / ("BUILD-INFO-db-specs.txt" if is_bundle else "BUILD-INFO-libdbspec.txt")
            elif name.startswith("include/"):
                continue  # the header is in the tagged source
            else:
                out = args.dest / name
            out.write_bytes(content)
            if name.endswith((".so", ".dylib")):
                out.chmod(0o755)
            print(out)
    print(f"libdbspec {version} ({target}) installed in {args.dest}")


main()
