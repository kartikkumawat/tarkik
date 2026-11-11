#!/usr/bin/env python3
"""Package the compiled tarkik PyO3 extension module into a PEP 427 Python wheel (.whl).

Uses only the Python 3.11+ standard library so binary wheels can be assembled
reliably without requiring external build tools when Cargo has compiled the cdylib.
"""

from __future__ import annotations

import argparse
import base64
import csv
import hashlib
import io
import os
import platform
import shutil
import sys
import sysconfig
import tomllib
import zipfile
from pathlib import Path


def sha256_record(data: bytes) -> tuple[str, int]:
    digest = hashlib.sha256(data).digest()
    encoded = base64.urlsafe_b64encode(digest).rstrip(b"=").decode("ascii")
    return f"sha256={encoded}", len(data)


def detect_wheel_tags() -> tuple[str, str, str, str]:
    """Return (python_tag, abi_tag, platform_tag, ext_suffix) for the active interpreter."""
    ver = f"{sys.version_info.major}{sys.version_info.minor}"
    py_tag = f"cp{ver}"

    ext_suffix = sysconfig.get_config_var("EXT_SUFFIX")
    if not ext_suffix:
        ext_suffix = ".pyd" if os.name == "nt" else ".so"

    gil_disabled = bool(sysconfig.get_config_var("Py_GIL_DISABLED")) or f"cp{ver}t" in ext_suffix
    abi_tag = f"cp{ver}{'t' if gil_disabled else ''}"

    plat = sysconfig.get_platform().replace("-", "_").replace(".", "_")
    if os.name == "nt" and plat == "win32" and platform.machine().endswith("64"):
        plat = "win_amd64"

    return py_tag, abi_tag, plat, ext_suffix


def locate_cdylib(repo_root: Path, target_dir: Path) -> Path:
    """Locate the compiled tarkik dynamic library built by Cargo."""
    if os.name == "nt":
        candidates = [target_dir / "release" / "tarkik.dll"]
    elif sys.platform == "darwin":
        candidates = [target_dir / "release" / "libtarkik.dylib"]
    else:
        candidates = [target_dir / "release" / "libtarkik.so"]

    for candidate in candidates:
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(
        f"Compiled Rust cdylib not found at {candidates[0]}. "
        "Run `cargo build --release -p tarkik-python --features extension-module` first."
    )


def build_metadata(pyproject: dict, readme_text: str) -> str:
    project = pyproject["project"]
    name = project["name"]
    version = project["version"]
    summary = project["description"]
    requires_python = project.get("requires-python", ">=3.10")
    license_str = project.get("license", "Apache-2.0")
    classifiers = project.get("classifiers", [])
    authors = project.get("authors", [])
    urls = project.get("urls", {})

    lines = [
        "Metadata-Version: 2.1",
        f"Name: {name}",
        f"Version: {version}",
        f"Summary: {summary}",
        f"License: {license_str}",
        f"Requires-Python: {requires_python}",
    ]

    if authors:
        author_names = ", ".join(a["name"] for a in authors if "name" in a)
        author_emails = ", ".join(
            f"{a['name']} <{a['email']}>" if "email" in a else a["name"]
            for a in authors
            if "name" in a
        )
        if author_names:
            lines.append(f"Author: {author_names}")
        if author_emails:
            lines.append(f"Author-email: {author_emails}")

    for label, url in urls.items():
        lines.append(f"Project-URL: {label}, {url}")

    for clf in classifiers:
        lines.append(f"Classifier: {clf}")

    lines.append("Description-Content-Type: text/markdown")
    lines.append("")
    lines.append(readme_text.strip() + "\n")
    return "\n".join(lines)


def build_wheel(repo_root: Path, out_dir: Path, target_dir: Path | None = None) -> Path:
    pyproject_path = repo_root / "pyproject.toml"
    pyproject = tomllib.loads(pyproject_path.read_text(encoding="utf-8"))

    project = pyproject["project"]
    dist_name = project["name"].replace("-", "_")
    version = project["version"]
    readme_rel = project.get("readme", "crates/tarkik-python/README.md")
    readme_text = (repo_root / readme_rel).read_text(encoding="utf-8")

    cargo_target = target_dir if target_dir is not None else (repo_root / "target")
    cdylib_path = locate_cdylib(repo_root, cargo_target)

    py_tag, abi_tag, plat_tag, ext_suffix = detect_wheel_tags()
    tag = f"{py_tag}-{abi_tag}-{plat_tag}"
    wheel_name = f"{dist_name}-{version}-{tag}.whl"
    dist_info = f"{dist_name}-{version}.dist-info"

    out_dir.mkdir(parents=True, exist_ok=True)
    wheel_path = out_dir / wheel_name

    metadata_bytes = build_metadata(pyproject, readme_text).encode("utf-8")
    wheel_bytes = (
        f"Wheel-Version: 1.0\n"
        f"Generator: tarkik-package-wheel {version}\n"
        f"Root-Is-Purelib: false\n"
        f"Tag: {tag}\n"
    ).encode("utf-8")
    top_level_bytes = f"{dist_name}\n".encode("utf-8")

    python_pkg_dir = repo_root / "python" / dist_name
    if not python_pkg_dir.is_dir():
        raise FileNotFoundError(f"Python package directory missing: {python_pkg_dir}")

    entries: list[tuple[str, bytes, bool]] = []

    # Include pure-Python wrapper, PEP 561 marker, and type stubs
    for fname in ("__init__.py", "py.typed", f"{dist_name}.pyi"):
        fpath = python_pkg_dir / fname
        if not fpath.is_file():
            raise FileNotFoundError(f"Required package file missing: {fpath}")
        entries.append((f"{dist_name}/{fname}", fpath.read_bytes(), False))

    # Include compiled native extension module as tarkik/tarkik<EXT_SUFFIX>
    ext_arcname = f"{dist_name}/{dist_name}{ext_suffix}"
    entries.append((ext_arcname, cdylib_path.read_bytes(), True))

    # Include dist-info metadata and license artifacts
    entries.append((f"{dist_info}/METADATA", metadata_bytes, False))
    entries.append((f"{dist_info}/WHEEL", wheel_bytes, False))
    entries.append((f"{dist_info}/top_level.txt", top_level_bytes, False))

    for lic_name in ("LICENSE", "NOTICE"):
        lic_path = repo_root / lic_name
        if lic_path.is_file():
            entries.append((f"{dist_info}/licenses/{lic_name}", lic_path.read_bytes(), False))

    record_buf = io.StringIO()
    csv_writer = csv.writer(record_buf, lineterminator="\n")

    with zipfile.ZipFile(wheel_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for arcname, data, is_exec in entries:
            zinfo = zipfile.ZipInfo(arcname)
            zinfo.compress_type = zipfile.ZIP_DEFLATED
            # Preserve standard POSIX permissions inside zip
            mode = 0o755 if is_exec else 0o644
            zinfo.external_attr = (mode & 0xFFFF) << 16
            zf.writestr(zinfo, data)
            hash_str, byte_len = sha256_record(data)
            csv_writer.writerow([arcname, hash_str, str(byte_len)])

        csv_writer.writerow([f"{dist_info}/RECORD", "", ""])
        zf.writestr(f"{dist_info}/RECORD", record_buf.getvalue().encode("utf-8"))

    # Quick structural check using shutil/zipfile
    with zipfile.ZipFile(wheel_path, "r") as zf:
        bad = zf.testzip()
        if bad is not None:
            raise RuntimeError(f"Corrupted wheel entry detected: {bad}")

    return wheel_path


def main() -> None:
    parser = argparse.ArgumentParser(description="Build a PEP 427 binary wheel for tarkik.")
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="Path to the repository root",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=None,
        help="Output directory for the generated wheel (defaults to <repo-root>/dist)",
    )
    parser.add_argument(
        "--target-dir",
        type=Path,
        default=None,
        help="Cargo target directory containing release/tarkik.dll",
    )
    args = parser.parse_args()

    repo_root = args.repo_root.resolve()
    out_dir = (args.out_dir if args.out_dir else repo_root / "dist").resolve()
    target_dir = args.target_dir.resolve() if args.target_dir else None

    wheel_path = build_wheel(repo_root, out_dir, target_dir)
    print(f"Built wheel: {wheel_path}")


if __name__ == "__main__":
    main()

