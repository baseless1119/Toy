import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release


class PackagingTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="toy-package-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        for filename in ["rust/Cargo.lock", "rust/LICENSE", "third_party/README.md", "docs/RELEASE_PACKAGE.md",
                         "docs/releases/0.2.0-rc.1.md", "rust/crates/toy-cli/Cargo.toml",
                         "rust/crates/toy-gui/Cargo.toml", "registry/dep/Cargo.toml",
                         "registry/dep/LICENSE-MIT", "registry/dep/fonts/OFL.txt"]:
            path = self.root / filename
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("fixture\n", encoding="utf-8")
        # Not every third-party license is named LICENSE; this declared file must be copied.
        self.metadata = {"workspace_members": ["cli", "gui"], "packages": [
            {"id": "cli", "name": "toy-cli", "version": "0.2.0-rc.1", "source": None,
             "manifest_path": str(self.root / "rust/crates/toy-cli/Cargo.toml")},
            {"id": "gui", "name": "toy-gui", "version": "0.2.0-rc.1", "source": None,
             "manifest_path": str(self.root / "rust/crates/toy-gui/Cargo.toml")},
            {"id": "dep", "name": "dep", "version": "1.0.0", "license": "MIT",
             "source": "registry+https://github.com/rust-lang/crates.io-index",
             "license_file": "fonts/OFL.txt", "manifest_path": str(self.root / "registry/dep/Cargo.toml")},
        ], "resolve": {"nodes": [
            {"id": "cli", "dependencies": ["dep"]},
            {"id": "gui", "dependencies": ["dep"]},
            {"id": "dep", "dependencies": []},
        ]}}
        self.binaries = self.root / "binaries"
        self.binaries.mkdir()
        for name in ["toy", "toy-gui", "toy.exe", "toy-gui.exe", "feishu-bridge", "agent"]:
            (self.binaries / name).write_bytes(b"fixture executable: " + name.encode())
        (self.root / ".toy").mkdir()
        (self.root / ".toy/gui.json").write_text('"PRIVATE_CONFIG_SENTINEL"', encoding="utf-8")
        self.commit = "a" * 40

    def bundle(self, target="x86_64-unknown-linux-gnu", metadata=None):
        return release.write_package(self.root, self.root / "output", "0.2.0-rc.1", self.commit,
                                     target, self.binaries, metadata or self.metadata, {"fixture": True})

    def contents(self, archive):
        if archive.suffix == ".zip":
            with zipfile.ZipFile(archive) as bundle:
                return {p: bundle.read(p) for p in bundle.namelist()}
        with tarfile.open(archive) as bundle:
            return {p.name: bundle.extractfile(p).read() for p in bundle.getmembers() if p.isfile()}

    def test_both_archives_have_only_explicit_payload_and_matching_checksums(self):
        for target in sorted(release.TARGETS):
            with self.subTest(target=target):
                archive = self.bundle(target)
                files = self.contents(archive)
                prefix = archive.name.removesuffix(".tar.gz").removesuffix(".zip") + "/"
                windows = target.endswith("windows-msvc")
                binary_names = ["toy.exe", "toy-gui.exe"] if windows else ["toy", "toy-gui"]
                expected = set(binary_names + ["LICENSE", "README.md", "RELEASE_NOTES.md", "BUILD.json",
                                               "THIRD_PARTY_NOTICES.json", "ASSET_NOTICES.md", "licenses/dep-1.0.0/LICENSE-MIT",
                                               "licenses/dep-1.0.0/fonts/OFL.txt"])
                self.assertEqual(set(files), {prefix + p for p in expected})
                self.assertNotIn(b"PRIVATE_CONFIG_SENTINEL", b"".join(files.values()))
                manifest = json.loads(files[prefix + "BUILD.json"])
                self.assertEqual(manifest["source_commit"], self.commit)
                self.assertEqual(manifest["cargo_lock_sha256"], release.digest(self.root / "rust/Cargo.lock"))
                self.assertFalse(manifest["signed"])
                for name in binary_names:
                    self.assertEqual(manifest["binaries_sha256"][name], hashlib.sha256(files[prefix + name]).hexdigest())
                self.assertEqual(archive.with_name(archive.name + ".sha256").read_text(),
                                 f"{release.digest(archive)}  {archive.name}\n")

    def test_linux_archive_preserves_executable_bits(self):
        with tarfile.open(self.bundle()) as bundle:
            binaries = [p for p in bundle.getmembers() if p.name.endswith(("/toy", "/toy-gui"))]
            self.assertEqual(len(binaries), 2)
            self.assertTrue(all(p.mode & 0o111 for p in binaries))
            self.assertTrue(all(p.uid == 0 and p.gid == 0 and not p.uname and not p.gname
                                for p in bundle.getmembers()))

    def test_never_overwrites_an_existing_candidate(self):
        archive = self.bundle()
        before = archive.read_bytes()
        with self.assertRaises(FileExistsError):
            self.bundle()
        self.assertEqual(archive.read_bytes(), before)

    def test_missing_binary_prevents_any_archive(self):
        (self.binaries / "toy-gui").unlink()
        with self.assertRaisesRegex(ValueError, "release executable"):
            self.bundle()
        self.assertEqual(list((self.root / "output").iterdir()), [])

    def test_missing_license_text_remains_visible_not_silently_cleared(self):
        (self.root / "registry/dep/LICENSE-MIT").unlink()
        (self.root / "registry/dep/fonts/OFL.txt").unlink()
        self.metadata["packages"][2].pop("license_file")
        files = self.contents(self.bundle())
        manifest = json.loads(next(v for k, v in files.items() if k.endswith("/BUILD.json")))
        notices = json.loads(next(v for k, v in files.items() if k.endswith("/THIRD_PARTY_NOTICES.json")))
        self.assertEqual(manifest["missing_license_texts"], ["dep 1.0.0"])
        self.assertFalse(notices["legal_clearance"])

    def test_ci_gate_refuses_archive_and_checksum_with_missing_license_texts(self):
        (self.root / "registry/dep/LICENSE-MIT").unlink()
        (self.root / "registry/dep/fonts/OFL.txt").unlink()
        self.metadata["packages"][2].pop("license_file")
        output = self.root / "ci-output"
        with self.assertRaisesRegex(ValueError, "Missing license texts.*dep 1.0.0"):
            release.write_package(self.root, output, "0.2.0-rc.1", self.commit,
                                  "x86_64-unknown-linux-gnu", self.binaries, self.metadata, {},
                                  require_license_texts=True)
        self.assertEqual(list(output.iterdir()), [])
        self.metadata["packages"][2]["license_file"] = "fonts/OFL.txt"
        (self.root / "registry/dep/fonts/OFL.txt").write_text("fixture license", encoding="utf-8")
        archive = release.write_package(self.root, output, "0.2.0-rc.1", self.commit,
                                        "x86_64-unknown-linux-gnu", self.binaries, self.metadata, {},
                                        require_license_texts=True)
        self.assertTrue(archive.is_file())
        self.assertTrue(archive.with_name(archive.name + ".sha256").is_file())

    def test_declared_license_cannot_read_outside_dependency(self):
        self.metadata["packages"][2]["license_file"] = "../../.toy/gui.json"
        with self.assertRaisesRegex(ValueError, "escapes"):
            self.bundle()
        self.assertEqual(list((self.root / "output").iterdir()), [])

    def test_missing_declared_license_refuses_packaging(self):
        self.metadata["packages"][2]["license_file"] = "absent"
        with self.assertRaisesRegex(ValueError, "missing"):
            self.bundle()

    def test_unknown_external_source_requires_manual_review(self):
        self.metadata["packages"][2]["source"] = "git+https://example.invalid/dependency"
        with self.assertRaisesRegex(ValueError, "Non-registry"):
            self.bundle()

    def test_inventory_uses_dependency_closure_not_unrelated_workspace_packages(self):
        metadata = copy.deepcopy(self.metadata)
        metadata["packages"].append({"id": "other", "name": "feishu-bridge", "version": "0.2.0-rc.1"})
        metadata["resolve"]["nodes"].append({"id": "other", "dependencies": []})
        self.assertEqual([p["id"] for p in release.dependency_packages(metadata)], ["dep", "cli", "gui"])

    def test_both_roots_are_required(self):
        self.metadata["workspace_members"] = ["cli"]
        with self.assertRaisesRegex(ValueError, "Both CLI and GUI"):
            release.dependency_packages(self.metadata)

    def test_version_report_must_match_all_build_identity_fields(self):
        report = "Toy\n  Version          0.2.0-rc.1\n  Git SHA          " + self.commit + "\n  Target           x86_64-unknown-linux-gnu\n  Build date       2026-11-13"
        args = ("0.2.0-rc.1", self.commit, "x86_64-unknown-linux-gnu", "2026-11-13")
        release.validate_report(report, *args)
        for field in args:
            with self.subTest(field=field), self.assertRaises(ValueError):
                release.validate_report(report.replace(field, "unknown"), *args)

    def test_dirty_or_untracked_source_is_refused_before_build(self):
        for status in [" M README.md", "?? rust/crates/api/src/codex.rs"]:
            with patch.object(release, "run", return_value=status), self.assertRaisesRegex(ValueError, "dirty"):
                release.clean_commit(self.root, "git")

    def test_clean_commit_is_checked(self):
        with patch.object(release, "run", side_effect=["", self.commit]):
            self.assertEqual(release.clean_commit(self.root, "git"), self.commit)
        with patch.object(release, "run", side_effect=["", "invalid"]), self.assertRaises(ValueError):
            release.clean_commit(self.root, "git")

    def test_stable_version_is_not_silently_packaged_as_release_candidate(self):
        (self.root / "rust/Cargo.toml").write_text('[workspace.package]\nversion="0.2.0"\n', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "candidate-only"):
            release.candidate_version(self.root)
        with self.assertRaises(ValueError):
            release.write_package(self.root, self.root / "output", "0.2.0", self.commit,
                                  "x86_64-unknown-linux-gnu", self.binaries, self.metadata, {})

    def test_invalid_output_is_rejected_before_any_build_command(self):
        args = SimpleNamespace(git="git", output=self.root / "rust/Cargo.toml")
        with patch.object(release, "clean_commit", return_value=self.commit), \
             patch.object(release, "candidate_version", return_value="0.2.0-rc.1"), \
             patch.object(release, "run") as command, self.assertRaisesRegex(ValueError, "Output"):
            release.package(args, self.root)
        command.assert_not_called()

    def supplement(self):
        source = self.root / "third_party/licenses/upstream/LICENSE"
        source.parent.mkdir(parents=True)
        source.write_bytes(b"unmodified fixture upstream license\n")
        checksum, commit = "b" * 64, "c" * 40
        row = {"name": "dep", "version": "1.0.0", "spdx": "MIT", "selected_license": "MIT",
               "crate_checksum": checksum, "vcs_commit": commit, "path_in_vcs": "dep",
               "repository": "https://github.com/fixture/upstream",
               "files": [{"path": source.relative_to(self.root).as_posix(), "sha256": release.digest(source),
                          "url": f"https://raw.githubusercontent.com/fixture/upstream/{commit}/LICENSE"}]}
        self.metadata["packages"][2]["repository"] = row["repository"]
        (self.root / "registry/dep/.cargo_vcs_info.json").write_text(
            json.dumps({"git": {"sha1": commit}, "path_in_vcs": "dep"}), encoding="utf-8")
        (self.root / "rust/Cargo.lock").write_text(
            f'[[package]]\nname="dep"\nversion="1.0.0"\nsource="registry+https://github.com/rust-lang/crates.io-index"\nchecksum="{checksum}"\n', encoding="utf-8")
        self.save_supplement(row)
        return row

    def save_supplement(self, row, **changes):
        data = {"schema_version": 1, "packages": [row], **changes}
        (self.root / "third_party/license-supplements.json").write_text(json.dumps(data), encoding="utf-8")

    def strict_bundle(self):
        return release.write_package(self.root, self.root / "output", "0.2.0-rc.1", self.commit,
                                     "x86_64-unknown-linux-gnu", self.binaries, self.metadata, {},
                                     require_license_texts=True)

    def assert_supplement_refused(self, message):
        with self.assertRaisesRegex(ValueError, message):
            self.strict_bundle()
        self.assertEqual(list((self.root / "output").iterdir()), [])

    def test_pinned_supplement_closes_missing_text_without_claiming_clearance(self):
        row = self.supplement()
        (self.root / "registry/dep/LICENSE-MIT").unlink()
        (self.root / "registry/dep/fonts/OFL.txt").unlink()
        self.metadata["packages"][2].pop("license_file")
        files = self.contents(self.strict_bundle())
        notices = json.loads(next(v for k, v in files.items() if k.endswith("/THIRD_PARTY_NOTICES.json")))
        self.assertFalse(notices["legal_clearance"])
        package = notices["packages"][0]
        self.assertFalse(package["missing_license_text"])
        self.assertEqual(package["supplement"]["vcs_commit"], row["vcs_commit"])
        self.assertEqual(package["license_texts"][0]["upstream_url"], row["files"][0]["url"])
        text = next(v for k, v in files.items() if k.endswith("/supplemental/00-LICENSE"))
        self.assertEqual(hashlib.sha256(text).hexdigest(), row["files"][0]["sha256"])
        build = json.loads(next(v for k, v in files.items() if k.endswith("/BUILD.json")))
        self.assertEqual(build["missing_license_texts"], [])
        self.assertEqual(build["license_supplements_sha256"], release.digest(self.root / "third_party/license-supplements.json"))

    def test_per_file_grammar_notice_is_copied_verbatim_with_encoded_source_url(self):
        row = self.supplement()
        source = self.root / "third_party/licenses/upstream/C#/C#.sublime-syntax"
        source.parent.mkdir(parents=True)
        original = b"# Copyright fixture author\r\n# MIT license declaration\r\n  \r\nname: C#\r\n"
        source.write_bytes(original)
        entry = {"path": source.relative_to(self.root).as_posix(), "sha256": release.digest(source),
                 "url": f"https://raw.githubusercontent.com/fixture/upstream/{row['vcs_commit']}/C%23/C%23.sublime-syntax"}
        row["files"].append(entry)
        self.save_supplement(row)
        for target in sorted(release.TARGETS):
            with self.subTest(target=target):
                archive = release.write_package(
                    self.root, self.root / "output", "0.2.0-rc.1", self.commit,
                    target, self.binaries, self.metadata, {}, require_license_texts=True)
                files = self.contents(archive)
                copied = next(v for k, v in files.items() if k.endswith("/supplemental/01-C#.sublime-syntax"))
                self.assertEqual(copied, original)
                notices = json.loads(next(v for k, v in files.items() if k.endswith("/THIRD_PARTY_NOTICES.json")))
                text = next(t for t in notices["packages"][0]["license_texts"]
                            if t.get("upstream_url") == entry["url"])
                self.assertEqual(text["sha256"], entry["sha256"])
                self.assertFalse(notices["legal_clearance"])

    def test_modified_supplement_is_not_accepted_as_a_license(self):
        row = self.supplement()
        (self.root / row["files"][0]["path"]).write_text("changed", encoding="utf-8")
        self.assert_supplement_refused("checksum mismatch")

    def test_stale_crate_checksum_requires_fresh_review(self):
        row = self.supplement()
        row["crate_checksum"] = "d" * 64
        self.save_supplement(row)
        self.assert_supplement_refused("stale supplemental crate checksum")

    def test_duplicate_supplement_does_not_shadow_the_first(self):
        row = self.supplement()
        self.save_supplement(row, packages=[row, row])
        self.assert_supplement_refused("Duplicate")

    def test_published_license_and_repository_must_match(self):
        row = self.supplement()
        for field, value in [("license", "Apache-2.0"), ("repository", "https://github.com/other/source")]:
            with self.subTest(field=field):
                before = self.metadata["packages"][2][field]
                self.metadata["packages"][2][field] = value
                self.assert_supplement_refused("published license/repository")
                self.metadata["packages"][2][field] = before

    def test_published_vcs_commit_and_crate_subdirectory_must_match(self):
        row = self.supplement()
        for field, value in [("vcs_commit", "d" * 40), ("path_in_vcs", "other")]:
            with self.subTest(field=field):
                changed = dict(row, **{field: value})
                self.save_supplement(changed)
                self.assert_supplement_refused("cargo_vcs_info")

    def test_supplement_cannot_read_private_project_files(self):
        row = self.supplement()
        row["files"][0]["path"] = "third_party/licenses/../../.toy/gui.json"
        self.save_supplement(row)
        self.assert_supplement_refused("escapes")

    def test_mutable_upstream_url_is_not_provenance(self):
        row = self.supplement()
        row["files"][0]["url"] = "https://raw.githubusercontent.com/fixture/upstream/main/LICENSE"
        self.save_supplement(row)
        self.assert_supplement_refused("immutable commit")

    def test_supplement_cannot_choose_an_undeclared_license(self):
        row = self.supplement()
        row["selected_license"] = "GPL-3.0-only"
        self.save_supplement(row)
        self.assert_supplement_refused("license choice")

    def test_compound_font_expression_cannot_drop_and_obligations(self):
        row = self.supplement()
        expression = "(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0"
        row["spdx"] = expression
        self.metadata["packages"][2]["license"] = expression
        row["selected_license"] = "MIT"
        self.save_supplement(row)
        self.assert_supplement_refused("license choice")
        row["selected_license"] = expression
        self.save_supplement(row)
        files = self.contents(self.strict_bundle())
        notices = json.loads(next(v for k, v in files.items() if k.endswith("/THIRD_PARTY_NOTICES.json")))
        self.assertEqual(notices["packages"][0]["supplement"]["selected_license"], expression)

    def test_missing_vendored_text_fails_even_with_registry_license_present(self):
        row = self.supplement()
        (self.root / row["files"][0]["path"]).unlink()
        self.assert_supplement_refused("missing")

    def test_supplement_file_count_is_bounded(self):
        row = self.supplement()
        row["files"] *= 33
        self.save_supplement(row)
        self.assert_supplement_refused("bounded license texts")

    def test_nonstandard_font_notice_is_explicitly_copied_not_the_font_binary(self):
        row = self.supplement()
        notice = self.root / "registry/dep/fonts/Hack-Regular.txt"
        notice.write_bytes(b"fixture font copyright and permission\n")
        asset = self.root / "registry/dep/fonts/fixture.ttf"
        asset.write_bytes(b"fixture font bytes")
        row["additional_license_files"] = [{"path": "fonts/Hack-Regular.txt", "sha256": release.digest(notice)}]
        row["source_assets"] = [{"path": "fonts/fixture.ttf", "sha256": release.digest(asset)}]
        self.save_supplement(row)
        files = self.contents(self.strict_bundle())
        self.assertTrue(any(p.endswith("/fonts/Hack-Regular.txt") for p in files))
        self.assertFalse(any(p.endswith(".ttf") for p in files))

    def test_supplement_rejects_a_symlinked_parent_not_just_a_symlinked_file(self):
        row = self.supplement()
        notice = self.root / "registry/dep/fonts/OFL.txt"
        row["additional_license_files"] = [{"path": "fonts/OFL.txt", "sha256": release.digest(notice)}]
        self.save_supplement(row)
        # Model the filesystem observation on both hosts without requiring the
        # Windows CreateSymbolicLink privilege or skipping the security branch.
        with patch("license_supplements.Path.is_symlink", autospec=True,
                        side_effect=lambda path: path == notice.parent):
            self.assert_supplement_refused("escapes")

    def test_changed_embedded_asset_requires_fresh_review(self):
        row = self.supplement()
        row["source_assets"] = [{"path": "fonts/OFL.txt", "sha256": "0" * 64}]
        self.save_supplement(row)
        self.assert_supplement_refused("checksum mismatch")

    def test_missing_explicit_font_notice_is_fatal(self):
        row = self.supplement()
        row["additional_license_files"] = [{"path": "fonts/missing.txt", "sha256": "0" * 64}]
        self.save_supplement(row)
        self.assert_supplement_refused("missing")

    def test_unknown_supplement_schema_is_not_silently_ignored(self):
        row = self.supplement()
        self.save_supplement(row, schema_version=2)
        self.assert_supplement_refused("Unsupported")

    def test_subprocess_failure_does_not_turn_into_a_success_report(self):
        with patch("release.subprocess.run", side_effect=subprocess.CalledProcessError(1, ["fixture"])), self.assertRaises(subprocess.CalledProcessError):
            release.run(["fixture"], self.root)


if __name__ == "__main__":
    unittest.main()
