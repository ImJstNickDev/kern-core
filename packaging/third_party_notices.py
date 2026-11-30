"""Collect original notice files from the locked Cargo graph for a release target."""
import argparse
import json
import re
import subprocess
from pathlib import Path


NOTICE_FILE = re.compile(
    r"^(?:(?:licen[cs]es?|copying|copyrights?|notices?|unlicen[cs]e|authors|patents)"
    r"|third[-_ ]party[-_ ](?:notices?|licen[cs]es?))(?:[._ -]|$)", re.I
)


def notice_files(package):
    root = Path(package["manifest_path"]).parent
    files = {
        path for path in root.rglob("*")
        if path.is_file() and (
            NOTICE_FILE.match(path.name)
            or any(part.lower() in {"licenses", "licences", "notices"}
                   for part in path.relative_to(root).parts[:-1])
        )
    }
    if package["license_file"]:
        files.add(root / package["license_file"])
    if not files:
        raise ValueError(f"No notice files for {package['name']} {package['version']}")
    for path in sorted(files):
        if not path.is_file() or not path.resolve().is_relative_to(root.resolve()):
            raise ValueError(f"Invalid license file in {package['name']}: {path.name}")
        body = path.read_bytes()
        if not body.strip() or b"\0" in body:
            raise ValueError(f"Expected a text notice in {package['name']}: {path.name}")
        yield path.relative_to(root).as_posix(), body


def release_dependencies(metadata, target):
    # Cargo tree applies the build's feature selection, including features that
    # differ between normal and test dependencies on the same crate.
    tree = subprocess.check_output([
        "cargo", "tree", "--locked", "--target", target, "--edges", "normal,build",
        "--prefix", "none", "--format", "{p}",
    ], text=True)
    by_version = {}
    for package in metadata["packages"]:
        by_version.setdefault((package["name"], package["version"]), []).append(package["id"])
    selected = set()
    for line in tree.splitlines():
        name, version, *_ = line.split()
        # If two sources publish the same name and version, retain both notices.
        selected.update(by_version[(name, version.removeprefix("v"))])
    return selected.difference(metadata["workspace_members"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, help="Rust target triple of the binary")
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--filter-platform", args.target,
    ]))
    external = release_dependencies(metadata, args.target)
    packages = sorted(
        (p for p in metadata["packages"] if p["id"] in external),
        key=lambda p: (p["name"], p["version"], p["source"] or ""),
    )
    # Assemble the document first. A missing notice must not leave a partial deliverable.
    sections = [f"Kern third-party notices\nCargo target: {args.target}\n"
                f"Dependency packages: {len(packages)}\n"
                "Includes notices for optional components shipped in these crate sources.\n".encode()]
    for package in packages:
        name, version = package["name"], package["version"]
        license_id = package["license"] or package["license_file"]
        sections.append(f"\n=== {name} {version} ===\nDeclared license: {license_id}\n".encode())
        for filename, body in notice_files(package):
            sections.extend([f"\n--- {filename} ---\n".encode(), body, b"\n"])
    args.output.write_bytes(b"".join(sections))


if __name__ == "__main__":
    main()
