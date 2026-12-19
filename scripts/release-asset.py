#!/usr/bin/env python3
"""Build prebuilt rpi-freehand release assets and the v1 release manifest.

The protocol is documented at
https://github.com/pi-rust/rpi-extension/blob/main/docs/prebuilt-distribution.md
and https://github.com/pi-rust/rpi-extension/blob/main/docs/rpi-extension.schema.json

Usage:
  release-asset.py package --target TARGET --repository OWNER/REPO --tag TAG --out DIR
  release-asset.py assemble --dir DIR --out FILE --repository OWNER/REPO --tag TAG
"""

import argparse
import hashlib
import json
import pathlib
import re
import subprocess
import tarfile
import tempfile
import zipfile

PACKAGE = "rpi-freehand"


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as source:
        for chunk in iter(lambda: source.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def cargo_metadata():
    return json.loads(run("cargo", "metadata", "--format-version", "1", "--locked"))


def find_package(metadata):
    for package in metadata["packages"]:
        if package["name"] == PACKAGE:
            return package
    raise SystemExit(f"package {PACKAGE} not found in cargo metadata")


def supported_targets(package):
    prebuilt = (
        (package.get("metadata") or {}).get("rpi", {}).get("prebuilt") or {}
    )
    targets = prebuilt.get("supported-targets")
    if not isinstance(targets, list) or not targets:
        raise SystemExit("Cargo.toml [package.metadata.rpi.prebuilt] supported-targets is missing")
    return targets


def sdk_identity(metadata, package):
    by_id = {item["id"]: item for item in metadata["packages"]}
    node = next(item for item in metadata["resolve"]["nodes"] if item["id"] == package["id"])
    dep = next(item for item in node["deps"] if item["name"] == "rpi_plugin_sdk")
    sdk = by_id[dep["pkg"]]
    source = pathlib.Path(sdk["manifest_path"]).parent / "src" / "lib.rs"
    match = re.search(
        r"pub const RPI_PLUGIN_ABI_VERSION_UNIFIED:\s*u32\s*=\s*(\d+)",
        source.read_text(encoding="utf-8"),
    )
    if not match:
        raise SystemExit(f"cannot determine plugin ABI of rpi-plugin-sdk {sdk['version']}")
    return {"version": sdk["version"], "plugin_abi": int(match.group(1))}


def library_name(package, target):
    lib = next(
        item for item in package["targets"] if "cdylib" in item.get("crate_types", [])
    )
    name = lib["name"]
    if "windows" in target:
        return f"{name}.dll"
    if "apple-darwin" in target:
        return f"lib{name}.dylib"
    return f"lib{name}.so"


def archive_format(target):
    return "zip" if "windows" in target else "tar.gz"


def make_archive(library, archive, fmt):
    if fmt == "zip":
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as bundle:
            bundle.write(library, library.name)
    else:
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.add(library, arcname=library.name)


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def distribution(archive, target, repository, tag, library):
    return {
        "url": f"https://github.com/{repository}/releases/download/{tag}/{archive.name}",
        "format": archive_format(target),
        "size": archive.stat().st_size,
        "sha256": sha256_file(archive),
        "library": {"path": library.name, "sha256": sha256_file(library)},
    }


def cmd_package(args):
    metadata = cargo_metadata()
    package = find_package(metadata)
    version = package["version"]
    name = package["name"]
    tag = args.tag or f"{name}-v{version}"
    if tag != f"{name}-v{version}":
        raise SystemExit(f"tag {tag} does not match package version {name}-v{version}")
    if args.target not in supported_targets(package):
        raise SystemExit(f"target {args.target} is not declared in supported-targets")
    host = re.search(r"^host: (.+)$", run("rustc", "-vV"), re.MULTILINE).group(1)
    if host != args.target:
        raise SystemExit(f"native host {host} does not match requested target {args.target}")

    subprocess.check_call(["cargo", "build", "--release", "--locked"])
    lib_name = library_name(package, args.target)
    library = pathlib.Path(metadata["target_directory"]) / "release" / lib_name
    if not library.is_file():
        raise SystemExit(f"missing compiled library {library}")

    out_dir = pathlib.Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    fmt = archive_format(args.target)
    archive = out_dir / f"{name}-{version}-{args.target}.{fmt}"
    make_archive(library, archive, fmt)
    repository = args.repository
    source_commit = run("git", "rev-parse", "HEAD")
    record = distribution(archive, args.target, repository, tag, library)
    fragment = {
        "schema_version": 1,
        "name": name,
        "version": version,
        "repository": f"https://github.com/{repository}",
        "tag": tag,
        "source_commit": source_commit,
        "sdk": sdk_identity(metadata, package),
        "target": args.target,
        "distribution": record,
    }
    write_json(out_dir / f"{name}.{args.target}.json", fragment)
    print(f"packaged {archive.name} ({record['size']} bytes, sha256 {record['sha256']})")


def verify_archive(archive, dist, library_path):
    if archive.stat().st_size != dist["size"]:
        raise SystemExit(f"size mismatch for {archive.name}")
    if sha256_file(archive) != dist["sha256"]:
        raise SystemExit(f"sha256 mismatch for {archive.name}")
    with tempfile.TemporaryDirectory() as temp:
        destination = pathlib.Path(temp)
        if dist["format"] == "zip":
            with zipfile.ZipFile(archive) as bundle:
                names = bundle.namelist()
                bundle.extractall(destination, filter="data")
        elif dist["format"] == "tar.gz":
            with tarfile.open(archive, "r:gz") as bundle:
                names = bundle.getnames()
                bundle.extractall(destination, filter="data")
        else:
            raise SystemExit(f"unsupported format {dist['format']}")
        if names != [library_path]:
            raise SystemExit(f"archive {archive.name} must contain only {library_path}, found {names}")
        extracted = destination / library_path
        if sha256_file(extracted) != dist["library"]["sha256"]:
            raise SystemExit(f"library sha256 mismatch for {archive.name}")


def cmd_assemble(args):
    directory = pathlib.Path(args.dir)
    metadata = cargo_metadata()
    package = find_package(metadata)
    name = package["name"]
    version = package["version"]
    tag = args.tag
    if tag != f"{name}-v{version}":
        raise SystemExit(f"tag {tag} does not match package version {name}-v{version}")
    expected_repository = f"https://github.com/{args.repository}"
    source_commit = run("git", "rev-parse", "HEAD")
    sdk = sdk_identity(metadata, package)
    targets = supported_targets(package)

    fragments = []
    for path in sorted(directory.glob(f"{name}.*.json")):
        fragments.append(json.loads(path.read_text(encoding="utf-8")))
    found_targets = sorted(fragment.get("target") for fragment in fragments)
    if found_targets != sorted(targets) or len(fragments) != len(targets):
        raise SystemExit(f"missing or duplicate platform artifacts: expected {sorted(targets)}, found {found_targets}")

    entries = {}
    for fragment in fragments:
        target = fragment["target"]
        if fragment.get("schema_version") != 1:
            raise SystemExit(f"bad schema_version in {target}")
        for key, expected in (
            ("name", name),
            ("version", version),
            ("repository", expected_repository),
            ("tag", tag),
            ("source_commit", source_commit),
            ("sdk", sdk),
        ):
            if fragment.get(key) != expected:
                raise SystemExit(f"{target}: {key} is {fragment.get(key)!r}, expected {expected!r}")
        dist = fragment["distribution"]
        archive_name = dist["url"].rsplit("/", 1)[1]
        archive = directory / archive_name
        if not archive.is_file():
            raise SystemExit(f"missing archive {archive}")
        verify_archive(archive, dist, dist["library"]["path"])
        if target not in targets:
            raise SystemExit(f"undeclared target {target}")
        entries[target] = dist

    manifest = {
        "schema_version": 1,
        "name": name,
        "version": version,
        "repository": expected_repository,
        "tag": tag,
        "source_commit": source_commit,
        "sdk": sdk,
        "targets": {target: entries[target] for target in targets},
    }
    write_json(pathlib.Path(args.out), manifest)
    print(f"wrote {args.out} with {len(entries)} targets")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    package = sub.add_parser("package")
    package.add_argument("--target", required=True)
    package.add_argument("--repository", required=True)
    package.add_argument("--tag", required=True)
    package.add_argument("--out", required=True)
    package.set_defaults(func=cmd_package)

    assemble = sub.add_parser("assemble")
    assemble.add_argument("--dir", required=True)
    assemble.add_argument("--out", required=True)
    assemble.add_argument("--repository", required=True)
    assemble.add_argument("--tag", required=True)
    assemble.set_defaults(func=cmd_assemble)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
