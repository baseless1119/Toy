# Third-party license and asset notices

This file is included as `ASSET_NOTICES.md` in Toy's candidate archives.
It documents the reviewed inputs; it does not relicense upstream work or provide
legal clearance. `THIRD_PARTY_NOTICES.json` is the per-package inventory, including
original copyright/permission texts, SHA256 and immutable upstream URLs.

## Supplemental license texts

`license-supplements.json` binds each exact crates.io name/version to the checksum
in `rust/Cargo.lock`, the published crate's `.cargo_vcs_info.json` commit and
subdirectory, its declared SPDX expression, and the hashes of unmodified texts
under `third_party/licenses/`. Packaging is offline: no network request, source
execution, or latest-branch lookup is performed. Changed versions, checksums,
license declarations, VCS identity, files or reviewed asset bytes require fresh
review. `.gitattributes` preserves the vendored bytes across native checkouts.

Where upstream offers `MIT OR Apache-2.0`, the supplement selects MIT; other
upstream notices/texts are retained, not represented as a new grant. The GPU
projects' short `COPYING` declarations are accompanied by their actual
`license/MIT` text, not treated as substitutes for the full permission text.
`hexf-parse`'s pinned README declares CC0; both that declaration and Creative
Commons' versioned CC0 1.0 legal text are included. The latter's URL and SHA256
identify a standard legal instrument, not an invented copyright grant.

The supplement also covers `epaint_default_fonts`' Rust-code license: the
presence of a font license alone does not supply the parent code's MIT text.
Its compound `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0` expression
is retained verbatim with both code-license texts and all font notices; an MIT
selection is **not** permitted to discard the `AND` font obligations.

## Embedded fonts (`epaint_default_fonts 0.36.2`)

The published crate embeds these unmodified font files. Their exact asset hashes
are checked, and the following original notices are copied from the same crate:

| Font | Original notice(s), under `licenses/epaint_default_fonts-0.36.2/fonts/` |
| --- | --- |
| Hack-Regular.ttf | `Hack-Regular.txt`: Source Foundry MIT copyright/permission, DejaVu public-domain statement and Bitstream Vera license/reserved-name conditions. |
| Ubuntu-Light.ttf | `UFL.txt`: Ubuntu Font Licence and its conditions. |
| NotoEmoji-Regular.ttf | `OFL.txt`: SIL Open Font License and its conditions. |
| emoji-icon-font.ttf | `emoji-icon-font-mit-license.txt`: John Slegers' MIT copyright/permission. |

The two nonstandard filenames are explicit checked inputs, not guessed by a
filename prefix. Font binaries are embedded by the dependency; they are not
added as separate payload files or sold separately. Toy does not rename or
modify these fonts. System CJK/emoji fonts optionally read by the GUI at runtime
are **not** copied into or redistributed with these archives.

## Current syntax and theme data (`lumis 0.19.5` / `lumis-core 6.2.0`)

The CLI uses Lumis's complete default Tree-sitter language set and the Dracula
terminal theme. Original license/notice files shipped in the resolved crates,
including nested theme notice directories, are copied by the recursive inventory.
Missing grammar/runtime parent texts are supplemented from the exact published
VCS commits, not latest branches. Grammar definitions and highlight query assets
are hash-bound where supplemented; generated native parsers remain bound by the
published crate checksums. No upstream generator was executed for the license
inspection, and source-to-generated-parser reproducibility is not claimed.

The current manifest has 38 exact-version supplements. This is not an inventory
of 38 licenses: the actual dependency closure and every copied text/hash appear
in `THIRD_PARTY_NOTICES.json`. Existing validator bounds and the strict
`--require-license-texts` gate are unchanged. Theme/grammar review and applicable
redistribution obligations still require a separate distribution decision;
`legal_clearance` remains false.

`tree-sitter-llvm 1.1.0` declares an unavailable
`https://github.com/tree-sitter/tree-sitter-LLVM` repository. Its published commit
`e886e094421f81037d72cee27a4e0b0067ed796b` is retrievable from the original author's
`benwilliamgraham/tree-sitter-llvm` repository. The manifest records both facts;
the published `Cargo.toml.orig` and `grammar.js` match that commit byte-for-byte.
The MIT text is copied from that same commit, not an inferred license or a
different revision. The declared repository/VCS identity validation is unchanged.

## Historical syntax and theme data (`syntect 5.3.0`)

**Historical only:** syntect and its dumps are absent from the current dependency
graph. The following documents older candidates; these vendored files/review
records remain in source history but are not attached to the current inventory.
Migration does not retroactively clear obligations for those older artifacts.

The published crate's four default dump files were hash-bound reviewed inputs.
In addition to syntect's own MIT notice, supplemental notices identify the exact
submodule commits recorded by syntect's published VCS commit:

| Source | Commit | Notice |
| --- | --- | --- |
| sublimehq/Packages | fa6b8629c95041bf262d4c1dab95c456a0530122 | Upstream `LICENSE`: permissive default with explicit per-file exceptions; this is **not** a blanket MIT grant. |
| sethlopezme/InspiredGitHub.tmtheme | 18ddb271179e118cfc2dd83abf88b915b7328a25 | Seth Lopez, MIT. |
| braver/Solarized | bcd6234b4f5f96d3fd27db079268b5757053072a | Koen Lageveen, MIT. |
| kkga/spacegray | 2703e93f559e212ef3895edd10d861a4383ce93d | Gadzhi Kharkharov, MIT. |

### Per-file exception inspection (2026-11-13)

A technical inspection of the pinned Packages tree (1,219 files) identified
74 `.sublime-syntax` inputs to the pinned syntect generator recipe. The source
tree's `third_party/syntect-review.json` records their paths, hashes, source archive
hash, notice mapping and review boundaries. The recipe reads these syntax files;
`Text/Plain text.tmLanguage` is not such an input. No downloaded upstream code
was executed for this inspection.

Three exceptions must not be lost behind the repository's default grant:

- `Rust/LICENSE.txt`: original MIT permission/disclaimer text, conservatively
  retained as the directory's license even though it does not use the exact
  `-license` suffix illustrated by the root grant.
- `C#/C#.sublime-syntax`: in-file MIT declaration and copyright for Sublime Text
  HQ Pty, @gwenzek, Matthew Winter @wintermi and Adam Lickel @lickel.
- `YAML/YAML.sublime-syntax`: complete in-file MIT notice for FichteFoll.

All three original files are now supplemental inputs and copied verbatim into
`licenses/syntect-5.3.0/supplemental/`, with immutable source URLs and SHA256.
The complete C# and YAML files are retained so their notices are not edited or
presented as reconstructed upstream originals. Original whitespace is preserved.
These notice copies are data, not runtime-loaded source or executable plugins.

Before the Lumis migration, the CLI enabled only embedded defaults and the
Oniguruma parser backend, without syntect's YAML/plist source-file loaders.
**That earlier change removed `yaml-rust`, not the embedded YAML grammar or its
copyright obligations.**

The inventory is a conservative dependency/source superset, not proof of each
byte's linkage, reproduced dump generation, or a complete legal opinion.
Technical discovery and notice inclusion do not supply maintainer distribution
approval: review of the exception mappings, fonts/themes and other obligations
remains a release gate. A successful text-presence check alone is not that review.

## Icons and artwork

Windows executable resources now use a multi-size ICO rendered by the
MIT-licensed `rust/crates/toy-gui/build_icon.rs`. At build time it reads
`assets/toy-icon.png` (the maintainer-provided application icon) and converts it
to uncompressed BMP icon entries; when that file is absent the build falls back
to the small blue/white T drawn from integer geometry. Root `assets/` artwork
other than the application icon is not copied into the archive; its provenance
has not been cleared for redistribution. Existing optional runtime lookup of
locally provided artwork remains unchanged.

## Boundaries

The strict packaging flag still refuses every unresolved license-text omission.
It is a necessary, not sufficient, distribution gate. No SPDX string, successful
build, zero missing-text count or CI artifact constitutes legal clearance.
Signed releases, real TTY/GUI acceptance and maintenance-risk decisions are
separate gates. No public release/tag/upload is authorized by this document.
