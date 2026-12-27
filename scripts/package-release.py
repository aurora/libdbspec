#!/usr/bin/env python3
"""Packages one asset of a libdbspec release (ADR-0003) into an output directory, after checking it.

    scripts/package-release.py linux-x64   VERSION LIBRARY            OUT [--glibc-max 2.28] [--objdump objdump]
    scripts/package-release.py windows-x64 VERSION DLL IMPORT_LIBRARY OUT [--objdump x86_64-w64-mingw32-objdump]
    scripts/package-release.py macos-arm64 VERSION LIBRARY            OUT [--macos-max 11.0] [--otool otool]
    scripts/package-release.py bundle      VERSION BUNDLE_JSON        OUT

linux-x64   dbspec-VERSION-linux-x64.tar.gz: libdbspec.so; fails if it needs a glibc symbol newer than --glibc-max.
windows-x64 dbspec-VERSION-windows-x64.zip: dbspec.dll, libdbspec.dll.a; fails if the DLL imports a MinGW or Visual
            C++ runtime DLL (only Windows system DLLs may be imported).
macos-arm64 dbspec-VERSION-macos-arm64.tar.gz: libdbspec.dylib; fails if it needs a macOS newer than --macos-max, loads
            anything but system libraries, or its install name is not @rpath/libdbspec.dylib.
bundle      db-specs-VERSION.zip: db-specs.json and database-specs' LICENSE; fails if the bundle has `verification`.

The library archives also hold include/dbspec.h and LICENSE; every archive holds BUILD-INFO.txt. Python standard
library only.
"""

import argparse
import hashlib
import io
import json
import re
import subprocess
import sys
import tarfile
import time
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parent.parent
specs_dir = root / "vendor" / "database-specs"


def run(*cmd: str, cwd: Path = root) -> str:
    return subprocess.run(cmd, cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def abi_version() -> str:
    header = (root / "include" / "dbspec.h").read_text()
    major = re.search(r"#define DBSPEC_ABI_VERSION_MAJOR (\d+)", header).group(1)
    minor = re.search(r"#define DBSPEC_ABI_VERSION_MINOR (\d+)", header).group(1)
    return f"{major}.{minor}"


def cargo_version() -> str:
    text = (root / "Cargo.toml").read_text()
    return re.search(r'^version = "([^"]+)"', text, re.M).group(1)


def build_info(version: str, extra: dict[str, str]) -> bytes:
    lines = {
        "libdbspec": version,
        "libdbspec commit": run("git", "rev-parse", "HEAD"),
        "ABI": abi_version(),
        "database-specs commit": run("git", "rev-parse", "HEAD", cwd=specs_dir),
        **extra,
    }
    return "".join(f"{k}: {v}\n" for k, v in lines.items()).encode()


def rust_info(target: str) -> dict[str, str]:
    try:
        rustc = run("rustc", "--version")
    except (OSError, subprocess.CalledProcessError):
        rustc = "?"
    return {"Rust target": target, "rustc": rustc}


def check_glibc(library: Path, maximum: str, objdump: str) -> str:
    symbols = run(objdump, "-T", str(library))
    versions = {tuple(int(p) for p in v.split(".")) for v in re.findall(r"GLIBC_([0-9.]+)", symbols)}
    if not versions:
        sys.exit(f"{library}: no GLIBC symbol versions found; is this a glibc build?")
    need = max(versions)
    limit = tuple(int(p) for p in maximum.split("."))
    need_text = ".".join(map(str, need))
    if need > limit:
        sys.exit(f"{library} needs glibc {need_text}, more than {maximum}: build it in the manylinux container")
    return need_text


# Runtime DLLs of compilers (MinGW: libgcc_s_seh-1, libwinpthread-1, libstdc++-6; MSVC: vcruntime, msvcp); anything
# else a Rust cdylib imports is part of Windows.
FORBIDDEN_DLL = re.compile(r"^(lib.*|vcruntime.*|msvcp.*)\.dll$", re.I)


def check_imports(dll: Path, objdump: str) -> list[str]:
    names = sorted(set(re.findall(r"DLL Name: (\S+)", run(objdump, "-p", str(dll)))), key=str.lower)
    if not names:
        sys.exit(f"{dll}: no imports found; is this a PE DLL?")
    bad = [n for n in names if FORBIDDEN_DLL.match(n)]
    if bad:
        sys.exit(f"{dll} imports {', '.join(bad)}: link the runtime statically or ship it (ADR-0003)")
    return names


MACOS_INSTALL_NAME = "@rpath/libdbspec.dylib"


def check_macos(library: Path, maximum: str, otool: str) -> tuple[str, list[str]]:
    """The oldest macOS the library runs on and the libraries it loads."""
    if "ARM64" not in run(otool, "-hv", str(library)):
        sys.exit(f"{library} is not an arm64 library")
    minos = re.search(r"LC_BUILD_VERSION.*?minos ([0-9.]+)", run(otool, "-l", str(library)), re.S)
    if not minos:
        sys.exit(f"{library}: no minimum macOS version found; is this a macOS build?")
    need = minos.group(1)
    if [int(p) for p in need.split(".")] > [int(p) for p in maximum.split(".")]:
        sys.exit(f"{library} needs macOS {need}, more than {maximum}: set MACOSX_DEPLOYMENT_TARGET")
    name = run(otool, "-D", str(library)).splitlines()[-1].strip()
    if name != MACOS_INSTALL_NAME:
        sys.exit(f"{library} has the install name {name}, not {MACOS_INSTALL_NAME}")
    loads = [m for m in re.findall(r"^\s+(\S+) \(compatibility", run(otool, "-L", str(library)), re.M) if m != name]
    bad = [m for m in loads if not m.startswith(("/usr/lib/", "/System/Library/"))]
    if bad or not loads:
        sys.exit(f"{library} loads {', '.join(bad) or 'nothing'}: only system libraries are expected")
    return need, loads


def add_file(files: dict[str, bytes], name: str, path: Path) -> None:
    files[name] = path.read_bytes()


def write_tar_gz(out: Path, prefix: str, files: dict[str, bytes]) -> None:
    with tarfile.open(out, "w:gz") as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(f"{prefix}/{name}")
            info.size = len(data)
            info.mtime = int(time.time())
            info.mode = 0o755 if name.endswith((".so", ".dylib")) else 0o644
            tar.addfile(info, io.BytesIO(data))


def write_zip(out: Path, prefix: str, files: dict[str, bytes]) -> None:
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in files.items():
            z.writestr(f"{prefix}/{name}", data)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("kind", choices=["linux-x64", "windows-x64", "macos-arm64", "bundle"])
    parser.add_argument("version")
    parser.add_argument("inputs", nargs="+", help="the files to package, then the output directory")
    parser.add_argument("--glibc-max", default="2.28")
    parser.add_argument("--objdump")
    parser.add_argument("--macos-max", default="11.0")
    parser.add_argument("--otool", default="otool")
    args = parser.parse_args()
    *inputs, out_dir = [Path(p) for p in args.inputs]
    out_dir.mkdir(parents=True, exist_ok=True)
    if not re.fullmatch(r"\d+\.\d+\.\d+|0\.0\.0-dryrun\.[0-9a-f]+", args.version):
        sys.exit(f"version {args.version!r} is not MAJOR.MINOR.PATCH")
    if not args.version.startswith("0.0.0-dryrun.") and args.version != cargo_version():
        sys.exit(f"version {args.version} differs from Cargo.toml's {cargo_version()}")

    files: dict[str, bytes] = {}
    if args.kind == "linux-x64":
        (library,) = inputs
        need = check_glibc(library, args.glibc_max, args.objdump or "objdump")
        add_file(files, "libdbspec.so", library)
        info = {**rust_info("x86_64-unknown-linux-gnu"), "glibc required": need,
                "SHA-256 libdbspec.so": sha256(library)}
        name = f"dbspec-{args.version}-linux-x64.tar.gz"
    elif args.kind == "windows-x64":
        dll, import_library = inputs
        imports = check_imports(dll, args.objdump or "x86_64-w64-mingw32-objdump")
        add_file(files, "dbspec.dll", dll)
        add_file(files, "libdbspec.dll.a", import_library)
        info = {**rust_info("x86_64-pc-windows-gnu"), "imports": ", ".join(imports),
                "SHA-256 dbspec.dll": sha256(dll)}
        name = f"dbspec-{args.version}-windows-x64.zip"
    elif args.kind == "macos-arm64":
        (library,) = inputs
        need, loads = check_macos(library, args.macos_max, args.otool)
        add_file(files, "libdbspec.dylib", library)
        info = {**rust_info("aarch64-apple-darwin"), "macOS required": need, "loads": ", ".join(loads),
                "SHA-256 libdbspec.dylib": sha256(library)}
        name = f"dbspec-{args.version}-macos-arm64.tar.gz"
    else:
        (bundle,) = inputs
        data = json.loads(bundle.read_text(encoding="utf-8"))
        if "verification" in data:
            sys.exit(f"{bundle} has a verification section: build it in a clean database-specs checkout")
        add_file(files, "db-specs.json", bundle)
        add_file(files, "LICENSE", specs_dir / "LICENSE")
        info = {"format_version": str(data.get("format_version")), "sections": ", ".join(sorted(data)),
                "SHA-256 db-specs.json": sha256(bundle)}
        name = f"db-specs-{args.version}.zip"

    if args.kind != "bundle":
        add_file(files, "include/dbspec.h", root / "include" / "dbspec.h")
        add_file(files, "LICENSE", root / "LICENSE")
    files["BUILD-INFO.txt"] = build_info(args.version, info)
    out = out_dir / name
    prefix = name.removesuffix(".tar.gz").removesuffix(".zip")
    (write_tar_gz if name.endswith(".tar.gz") else write_zip)(out, prefix, files)
    print(f"{out}: {', '.join(files)}")
    print(files["BUILD-INFO.txt"].decode(), end="")


main()
