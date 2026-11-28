"""Offline, checksum-bound license supplements; never fetch or execute upstream code."""
import json
from pathlib import Path, PurePosixPath
import re
import tomllib


def checked_file(base, entry, digest):
    relative = entry.get("path", "")
    if not isinstance(relative, str) or not relative or "\\" in relative:
        raise ValueError("Invalid supplemental source path")
    parts = PurePosixPath(relative)
    if parts.is_absolute() or ".." in parts.parts or ":" in relative:
        raise ValueError("Supplemental source path escapes its root")
    path = base / Path(relative)
    if any(base.joinpath(*parts.parts[:i]).is_symlink() for i in range(1, len(parts.parts) + 1)) or not path.resolve().is_relative_to(base.resolve()):
        raise ValueError("Supplemental source path escapes its root")
    if not path.is_file() or path.stat().st_size > 2_000_000:
        raise ValueError("Supplemental source file missing or too large: " + relative)
    if not re.fullmatch(r"[0-9a-f]{64}", entry.get("sha256", "")) or digest(path) != entry["sha256"]:
        raise ValueError("Supplemental source checksum mismatch: " + relative)
    return path


def load_supplements(root, digest):
    manifest = root / "third_party/license-supplements.json"
    if not manifest.exists():
        return {}
    if manifest.is_symlink() or manifest.stat().st_size > 2_000_000:
        raise ValueError("Invalid supplemental license manifest")
    data = json.loads(manifest.read_text(encoding="utf-8"))
    if data.get("schema_version") != 1 or not isinstance(data.get("packages"), list) or len(data["packages"]) > 256:
        raise ValueError("Unsupported supplemental license manifest")
    lock = tomllib.loads((root / "rust/Cargo.lock").read_text(encoding="utf-8"))
    checksums = {(p["name"], p["version"]): p.get("checksum") for p in lock["package"]
                 if p.get("source") == "registry+https://github.com/rust-lang/crates.io-index"}
    result = {}
    for row in data["packages"]:
        key = (row["name"], row["version"])
        if key in result or not re.fullmatch(r"[0-9a-f]{64}", row.get("crate_checksum", "")) or checksums.get(key) != row["crate_checksum"]:
            raise ValueError("Duplicate or stale supplemental crate checksum: " + repr(key))
        if not re.fullmatch(r"[0-9a-f]{40}", row.get("vcs_commit", "")) or not re.fullmatch(r"https://github.com/[\w.-]+/[\w.-]+", row.get("repository", "")):
            raise ValueError("Supplement requires a pinned upstream GitHub commit")
        # Only choose a branch of a simple OR expression. Compound expressions
        # must remain verbatim: choosing MIT must never waive an AND font term.
        expression = row["spdx"]
        simple_or = re.fullmatch(r"[\w.+-]+(?: OR [\w.+-]+)*", expression)
        if row.get("selected_license") != expression and not (
                simple_or and row.get("selected_license") in expression.split(" OR ")):
            raise ValueError("Supplemental license choice is not in the published SPDX expression")
        if not isinstance(row.get("files"), list) or not 1 <= len(row["files"]) <= 32:
            raise ValueError("Supplement requires bounded license texts")
        paths = set()
        for entry in row["files"]:
            if entry["path"] in paths or not entry["path"].startswith("third_party/licenses/"):
                raise ValueError("Duplicate or non-vendored supplemental license")
            paths.add(entry["path"])
            checked_file(root, entry, digest)
            url = entry.get("url", "")
            if not re.fullmatch(r"https://raw.githubusercontent.com/[\w.-]+/[\w.-]+/[0-9a-f]{40}/[^?#]+", url) and not (
                    row["spdx"] == "CC0-1.0" and url == "https://creativecommons.org/publicdomain/zero/1.0/legalcode.txt"):
                raise ValueError("License source is not an immutable commit or versioned CC0 legal text")
        for field in ("additional_license_files", "source_assets"):
            if not isinstance(row.get(field, []), list) or len(row.get(field, [])) > 32:
                raise ValueError("Unbounded supplemental asset references")
        result[key] = row
    return result


def validate_package(package, directory, supplements, digest):
    row = supplements.get((package["name"], package["version"]))
    if row is None:
        return None
    if row["spdx"] != package.get("license") or row["repository"] != "/".join((package.get("repository") or "").rstrip("/").split("/")[:5]):
        raise ValueError("Supplement does not match published license/repository")
    vcs = json.loads((directory / ".cargo_vcs_info.json").read_text(encoding="utf-8"))
    if vcs.get("git", {}).get("sha1") != row["vcs_commit"] or vcs.get("path_in_vcs") != row.get("path_in_vcs"):
        raise ValueError("Supplement does not match published .cargo_vcs_info.json")
    for entry in row.get("additional_license_files", []) + row.get("source_assets", []):
        checked_file(directory, entry, digest)
    return row
