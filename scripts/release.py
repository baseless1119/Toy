#!/usr/bin/env python3
"""Build unsigned, trusted-local RC candidates. Never creates tags or releases."""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

from license_supplements import checked_file, load_supplements, validate_package

TARGETS = {"x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"}
ROOTS = {"toy-cli", "toy-gui"}


def run(command, root, env=None, timeout=None):
    return subprocess.run(command, cwd=root, env=env, stdin=subprocess.DEVNULL,
                          capture_output=True, text=True, encoding="utf-8", errors="replace", check=True, timeout=timeout).stdout.strip()


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def clean_commit(root, git):
    if run([git, "status", "--porcelain=v1", "--untracked-files=all"], root):
        raise ValueError("Refusing to package dirty source (including untracked files)")
    commit = run([git, "rev-parse", "HEAD"], root)
    if not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", commit):
        raise ValueError("Invalid source commit")
    return commit


def candidate_version(root):
    config = tomllib.loads((root / "rust/Cargo.toml").read_text(encoding="utf-8"))
    version = config["workspace"]["package"]["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+-rc\.\d+", version):
        raise ValueError("This candidate-only packager requires an -rc.N workspace version")
    return version


def validate_report(report, version, commit, target, date):
    expected = ["Toy", f"  Version          {version}", f"  Git SHA          {commit}",
                f"  Target           {target}", f"  Build date       {date}"]
    if report.splitlines() != expected:
        raise ValueError("Built CLI --version does not match source/build identity: " + report)


def dependency_packages(metadata):
    packages = {p["id"]: p for p in metadata["packages"]}
    roots = {p["id"] for p in packages.values()
             if p["id"] in metadata["workspace_members"] and p["name"] in ROOTS}
    if {packages[p]["name"] for p in roots} != ROOTS:
        raise ValueError("Both CLI and GUI workspace roots are required")
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    visited, pending = set(), list(roots)
    while pending:
        ident = pending.pop()
        if ident not in visited:
            visited.add(ident)
            pending.extend(nodes[ident]["dependencies"])
    return sorted((packages[p] for p in visited), key=lambda p: (p["name"], p["version"]))


def license_inventory(metadata, root, destination):
    """Include the resolved dependency closure, including build/proc-macro deps.

    This is a conservative source inventory, NOT a legal clearance or an exact
    list of code linked into each executable. Missing texts remain explicit.
    """
    records = []
    supplements = load_supplements(root, digest)
    for package in dependency_packages(metadata):
        directory = Path(package["manifest_path"]).parent.resolve()
        source = package["source"]
        if source is None:
            if not directory.is_relative_to((root / "rust/crates").resolve()):
                raise ValueError("Local package outside committed Rust crates")
            continue
        if source != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError("Non-registry or non-crates.io dependencies require manual packaging review")
        files = {p for p in directory.rglob("*") if p.is_file() and
                 (p.name.upper().startswith(("LICENSE", "LICENCE", "LICENSING", "COPYING", "COPYRIGHT", "NOTICE", "OFL", "UFL", "UNLICENSE", "EULA"))
                  or p.name.lower().endswith(".license"))}
        if package.get("license_file"):
            explicit = directory / package["license_file"]
            if not explicit.is_file():
                raise ValueError("Declared dependency license file is missing")
            files.add(explicit)
        supplement = validate_package(package, directory, supplements, digest)
        if supplement:
            files.update(checked_file(directory, entry, digest)
                         for entry in supplement.get("additional_license_files", []))
        copied = []
        for path in sorted(files):
            if path.is_symlink() or not path.resolve().is_relative_to(directory):
                raise ValueError("Dependency license escapes its source directory")
            if path.stat().st_size > 2_000_000:
                raise ValueError("Unexpectedly large license file")
            relative = Path("licenses") / f"{package['name']}-{package['version']}" / path.relative_to(directory)
            output = destination / relative
            output.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, output)
            copied.append({"path": relative.as_posix(), "sha256": digest(output)})
        if supplement:
            for index, entry in enumerate(supplement["files"]):
                relative = Path("licenses") / f"{package['name']}-{package['version']}" / "supplemental" / f"{index:02d}-{Path(entry['path']).name}"
                output = destination / relative
                output.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(checked_file(root, entry, digest), output)
                if digest(output) != entry["sha256"]:
                    raise ValueError("Supplemental license changed while copying")
                copied.append({"path": relative.as_posix(), "sha256": entry["sha256"],
                               "upstream_url": entry["url"]})
        record = {"name": package["name"], "version": package["version"],
                  "source": source, "spdx": package.get("license"),
                  "license_texts": copied, "missing_license_text": not copied}
        if supplement:
            record["supplement"] = {key: value for key, value in supplement.items()
                                    if key not in ("name", "version", "spdx", "files", "additional_license_files")}
        records.append(record)
    return records


def write_package(root, output, version, commit, target, binaries, metadata, build,
                  require_license_texts=False):
    if target not in TARGETS or not re.fullmatch(r"\d+\.\d+\.\d+-rc\.\d+", version):
        raise ValueError("Unsupported candidate version/target")
    windows = target.endswith("windows-msvc")
    name = f"toy-{version}-{target}"
    output.mkdir(parents=True, exist_ok=True)
    archive = output / (name + (".zip" if windows else ".tar.gz"))
    checksum = output / (archive.name + ".sha256")
    if archive.exists() or checksum.exists():
        raise FileExistsError("Refusing to overwrite a candidate archive/checksum")
    with tempfile.TemporaryDirectory(prefix="toy-package-", dir=output) as temporary:
        stage = Path(temporary) / name
        stage.mkdir()
        binary_hashes = {}
        for binary in ("toy", "toy-gui"):
            filename = binary + (".exe" if windows else "")
            source = binaries / filename
            if not source.is_file() or source.is_symlink():
                raise ValueError("Missing/non-regular release executable: " + filename)
            shutil.copyfile(source, stage / filename)
            (stage / filename).chmod(0o755)
            binary_hashes[filename] = digest(stage / filename)
        for source, filename in [("rust/LICENSE", "LICENSE"),
                                 ("docs/RELEASE_PACKAGE.md", "README.md"),
                                 (f"docs/releases/{version}.md", "RELEASE_NOTES.md"),
                                 ("third_party/README.md", "ASSET_NOTICES.md")]:
            shutil.copyfile(root / source, stage / filename)
        inventory = license_inventory(metadata, root, stage)
        missing = [p["name"] + " " + p["version"] for p in inventory if p["missing_license_text"]]
        if require_license_texts and missing:
            raise ValueError("Missing license texts; refusing distributable archive: " + ", ".join(missing))
        (stage / "THIRD_PARTY_NOTICES.json").write_text(
            json.dumps({"scope": "resolved CLI+GUI source dependency closure (includes build dependencies)",
                        "legal_clearance": False, "packages": inventory}, indent=2) + "\n", encoding="utf-8")
        manifest = {"schema_version": 1, "version": version, "source_commit": commit,
                    "target": target, "profile": "release", "signed": False,
                    "cargo_lock_sha256": digest(root / "rust/Cargo.lock"),
                    "binaries_sha256": binary_hashes, "build": build,
                    "license_supplements_sha256": digest(root / "third_party/license-supplements.json")
                    if (root / "third_party/license-supplements.json").is_file() else None,
                    "missing_license_texts": missing}
        (stage / "BUILD.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        temporary_archive = Path(temporary) / archive.name
        if windows:
            with zipfile.ZipFile(temporary_archive, "w", compression=zipfile.ZIP_DEFLATED) as bundle:
                for path in sorted(stage.rglob("*")):
                    if path.is_file():
                        bundle.write(path, path.relative_to(stage.parent).as_posix())
        else:
            def public_metadata(info):
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                executables = {f"{name}/{binary}" for binary in binary_hashes}
                info.mode = 0o755 if info.isdir() or info.name in executables else 0o644
                return info
            with tarfile.open(temporary_archive, "w:gz") as bundle:
                bundle.add(stage, arcname=name, filter=public_metadata)
        # Single packager owner per output directory; no multi-file transaction/fsync promise.
        temporary_archive.replace(archive)
        checksum.write_text(f"{digest(archive)}  {archive.name}\n", encoding="ascii", newline="\n")
    return archive


def package(args, root):
    commit = clean_commit(root, args.git)
    version = candidate_version(root)
    output = args.output.resolve()
    if not output.is_relative_to((root / "rust/target").resolve()) or output == root / "rust/target":
        raise ValueError("Output must be a child of ignored rust/target (never project/config files)")
    env = dict(os.environ)
    date = datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    env.update({"GIT_SHA": commit, "TARGET": args.target, "TOY_BUILD_DATE": date})
    compiler = run([args.rustc, "-vV"], root, env)
    if f"host: {args.target}" not in compiler.splitlines():
        raise ValueError("Native builds only; target must match rustc host")
    locked = ["--locked"] + (["--offline"] if args.offline else [])
    metadata = json.loads(run([args.cargo, "metadata", "--manifest-path", "rust/Cargo.toml",
                               "--format-version", "1", "--filter-platform", args.target, *locked], root, env))
    run([args.cargo, "build", "--manifest-path", "rust/Cargo.toml", "--release",
         "--target", args.target, "-p", "toy-cli", "-p", "toy-gui", "--bins", *locked], root, env)
    binaries = Path(metadata["target_directory"]) / args.target / "release"
    executable = binaries / ("toy.exe" if args.target.endswith("windows-msvc") else "toy")
    with tempfile.TemporaryDirectory(prefix="toy-version-smoke-") as home:
        isolated = dict(env, HOME=home, USERPROFILE=home)
        report = run([str(executable), "--version"], Path(home), isolated, timeout=10)
    validate_report(report, version, commit, args.target, date)
    if clean_commit(root, args.git) != commit:
        raise ValueError("Source changed during build")
    build = {"date_utc": date, "rustc": compiler,
             "cargo": run([args.cargo, "--version"], root, env),
             "platform": platform.platform(), "cli_version_report": report}
    archive = write_package(root, output / commit, version, commit, args.target, binaries,
                            metadata, build, require_license_texts=args.require_license_texts)
    print(archive)
    print(archive.with_name(archive.name + ".sha256"))
    print("Unsigned candidate only; license inventory is not clearance; no tag/release was created.")


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=sorted(TARGETS), required=True)
    parser.add_argument("--output", type=Path, default=root / "rust/target/release-artifacts")
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--rustc", default="rustc")
    parser.add_argument("--git", default="git")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--require-license-texts", action="store_true",
                        help="Refuse archive creation if dependency license texts are missing (CI upload gate)")
    try:
        package(parser.parse_args(), root)
    except subprocess.CalledProcessError as error:
        parser.exit(1, f"Command failed ({error.returncode}): {error.cmd}\n{error.stderr}\n")
    except (ValueError, OSError, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"Candidate packaging refused: {error}\n")


if __name__ == "__main__":
    main()
