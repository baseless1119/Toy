# Dependency security baseline

## Current maintenance migration (2026-11-14)

The CLI replaces syntect 5.3.0 with **lumis 0.19.5**, retaining its full default
Tree-sitter language set, terminal highlighting, unknown-language plain-text
fallback and line backgrounds. Tests cover Rust, C#, YAML, Python, TypeScript and
JSON, Unicode/emoji, whitespace, missing trailing newlines and incomplete code.
The GUI moves from eframe 0.31.1 to **0.36.2** (manifest constraint `0.36`), whose
maintained Fontations stack uses skrifa/harfrust instead of ab_glyph/ttf-parser.
The lockfile no longer contains syntect, bincode, paste, ttf-parser,
owned_ttf_parser or ab_glyph. This is a normal implementation/dependency migration,
not a renamed crate, audit ignore or disabled highlighting/font feature.

A fresh OSV full-lockfile scan of **572 registry package versions** returned
**zero advisory matches**, including zero unmaintained matches, with `ignore=[]`.
Lockfile SHA256: `7837e42ff64a84054023037278ca2e34214a01230ee0ee4ab4acaa3d6691d6de`.
Evidence: ignored `rust/target/maintained-deps-{osv-query,osv-result,audit-summary}.json`.
This is a point-in-time OSV result, not a guarantee of safety or a fresh local
RustSec CLI audit. Exact-SHA first-attempt remote CI is recorded separately;
older successful audits and failed workflows below remain historical evidence.

Rust 1.100.0 Windows/Linux worktree workspace tests, strict all-target Clippy and
fmt pass. New GUI regressions exercise actual `App::logic`/`App::ui`, hidden-UI
canonical completion/save/exit, chat/settings drawing, screenshot event/PNG/close,
and current wheel input rather than residual smooth scrolling. Headless shapes
and injected screenshot pixels are not GPU rendering or manual visual acceptance;
no runner-specific CJK language pack is required. The product still attempts its
normal system-font installation.

Initial Linux workspace shell tests hit their original 1,000-ms timeout. A fixed
two-case diagnostic used the identical test executable: Cargo's 74 injected
`LD_LIBRARY_PATH` entries on WSL-mounted NTFS reproduced failure; without those
entries the full runtime suite passed. Official local Linux gates use a native
WSL filesystem build directory, retaining Cargo's environment, every assertion,
sandbox behavior and the original timeout. Runtime production/test source is
unchanged. Partial/interrupted builds and earlier failures are retained; no CI
rerun or timeout relaxation is used to claim this result.

License supplements bind the new exact versions/checksums and published VCS
commits. The ecolor 0.37.0 published commit could not be retrieved; 0.36.2 was
selected normally instead of inventing provenance. Its egui-family commit is
`49682f8baa058bf49e011035cfbd6e825f88a5ef`. Tree-sitter LLVM's published repository
URL is stale: its **same published commit**, not another revision, is available
from the author repository, with `Cargo.toml` and `grammar.js` matching the crate
byte-for-byte. The supplement retains the declared URL and records that distinction.
See [third-party notices](../third_party/README.md) for fonts, syntax/themes and
historical syntect inputs. Text presence, audit success and build success do not
constitute legal clearance, redistribution approval or full GUI/TTY acceptance.

## Historical baseline and follow-ups

## Scope and verification (2026-11-12)

The committed `rust/Cargo.lock` was checked against OSV's crates.io database using
`POST https://api.osv.dev/v1/querybatch`, with one package name/version query per
registry package. Every remaining advisory was fetched individually via
`GET https://api.osv.dev/v1/vulns/{id}` to distinguish vulnerabilities from
informational maintenance notices. This includes dependencies for all platforms,
not only the current host's dependency graph.

Result: **no known vulnerability or unsoundness advisories in that scan**.
Five informational **unmaintained** notices remain (listed below). This is a
point-in-time result, not a guarantee that dependencies have no vulnerabilities.
At that initial check the Dependabot endpoint returned HTTP 401, so the ten
reported alerts could not be matched. That access limitation is historical;
the authenticated verification below supersedes it.

## Release preflight recheck (2026-11-13)

A fresh full-lockfile OSV querybatch scanned **487 registry package versions**
from committed `d789210` and returned the same five advisory IDs listed below.
Each full advisory was fetched; all five report `informational: unmaintained`.
No vulnerability/unsoundness advisory was returned by this point-in-time scan.
The lockfile is unchanged; no advisory ignores or dependency migrations were added.

Evidence: ignored `rust/target/release-preflight-{osv-query,osv-result,audit-summary}.json`
and `release-preflight-audit.log`. This is not a fresh RustSec CLI audit or an
independent proof of dependency safety. Unauthenticated GitHub Actions runs API
returned HTTP 404, and Dependabot alerts API returned HTTP 401. Those initial
requests were not successful checks; subsequent authenticated results follow.
See [RELEASE_READINESS.md](RELEASE_READINESS.md) for the remaining release gates.

## Authenticated GitHub verification (2026-11-13)

Existing noninteractive Git credentials successfully accessed the private
repository's Actions and Dependabot APIs. A complete, unpaginated all-state alert
query returned **10 alerts, all `fixed`, zero open and zero dismissed**:

| Alert | Package | Advisory |
| --- | --- | --- |
| #11 | glib | GHSA-wrw7-89jp-8q8g |
| #10 | rustls | GHSA-w44r-93j7-qv28 |
| #9 | rustls | GHSA-c8m5-c952-6cm4 |
| #8 | rustls | GHSA-h2v8-394m-p7vv |
| #7 | rustls | GHSA-2mjx-qc3c-rqvc |
| #6 | quinn-proto | GHSA-4w2j-m93h-cj5j |
| #5 | rustls-webpki | GHSA-82j2-j2ch-gfr8 |
| #4 | rand | GHSA-cq8v-f236-94qc |
| #3 | rustls-webpki | GHSA-965h-392x-2mh5 |
| #2 | rustls-webpki | GHSA-xgp8-3hg3-c2mh |

The API reports fixes on 2026-11-11; no alert was dismissed to make this result.
This does not resolve the five separate RustSec maintenance notices below.
Evidence: ignored `release-blockers-dependabot.{json,log}` (no credentials).

Runs `43375966700` (`c153b3c`) and `43368291087` (`d02e087`) actually **failed**
Linux/Windows strict Clippy; their workspace tests and Security audit passed.
Downloaded logs identify Rust **1.100.0**, newer than the original local 1.99.1,
and the newly enforced `map_unwrap_or` lint. Local 1.100.0 reproduction found and
replaced 15 such chains without suppressing the lint or changing fallback values.
The corrected worktree, isolated clean candidate, and delivered commit
`5bf9b9ba6844fb34cea52fcce7497a73fa222acb` pass both platforms' workspace tests,
all-targets Clippy and fmt on Rust 1.100.0. Authenticated exact-SHA verification of
[run 43390144780](https://github.com/baseless1119/Toy/actions/runs/43390144780)
confirms its **first attempt succeeded**: both platform checks, advisories and the
additional Security audit check all passed. Downloaded logs confirm Rust 1.100.0
on both runners. RustSec database commit `af7b3ec33460b8e2de8d422e16d628518891a519`
reports zero vulnerabilities, five unmaintained warnings, and an empty ignore
list. A fresh complete Dependabot query still returns the same ten fixed alerts.
Evidence: ignored `release-blockers-remote-code.json` and
`release-remote-43390144780/`. The local monitor initially expected only the three
workflow jobs; the API also returned the audit action's additional Security audit
job. After explicitly requiring all four successes, the same already-successful
run was verified again; no workflow was rerun. These checks do not close legal,
manual interaction, or maintenance-risk acceptance gates.

## Remediation

Updated the compatible dependency graph and lockfile, including:

| Package | Previous | Updated |
| --- | --- | --- |
| pulldown-cmark | 0.13.3 | 0.13.6 |
| quick-xml | 0.38.4 / 0.41.0 | 0.41.0 / 0.42.0 |
| quinn-proto | 0.11.14 | 0.11.19 |
| rand | 0.9.2 | 0.10.3 (0.8.8 also remains) |
| rustix | 1.1.4 | 1.1.6 (0.38.44 also remains) |
| rustls | 0.23.37 | 0.23.46 |
| rustls-webpki | 0.103.10 | 0.103.16 |
| tokio | 1.50.0 | 1.54.1 |
| webpki-roots | 1.0.6 | 1.0.12 |

The Windows-only `tray-icon` adapter now uses 0.26.1 with default features
turned off. Its unused Linux GTK/libappindicator backend previously pulled
`glib` 0.18.5 (RUSTSEC-2024-0429 / GHSA-wrw7-89jp-8q8g) into the lockfile.
The upgrade removes that dependency chain entirely instead of suppressing the
advisory or patching third-party unsafe code. Windows compilation, tests and
strict Clippy validate the updated tray API.

## Windows foreground-job dependency review

The approved process-cleanup slice adds Windows-only `process-wrap` 10.0.1
(MIT OR Apache-2.0; Rust 1.87), default features disabled, with `tokio1`,
`job-object`, `kill-on-drop`, and `creation-flags`. Windows 0.62.2 supplies
creation-flag types/constants. Toy keeps `unsafe_code = forbid`; the dependency
encapsulates Win32 operations. The job is lifecycle ownership, not a sandbox.

Review covered suspended creation, assign-before-resume, RAII job/port handle
closure, kill-on-close, and assignment/resume failure cleanup. Toy deliberately
avoids the job wrapper's completion-port wait/poll semantics and ownership-removing
`into_inner`: only the borrowed native root is polled/waited, while the outer
wrapper remains owned through termination. Tests verify pipe EOF, grandchildren
and failure-before-resume rather than trusting a completion notification.

The lockfile adds nine registry packages: `process-wrap 10.0.1`,
`futures 0.3.34`, `futures-executor 0.3.34`, `nix 0.31.3`, `windows 0.62.2`,
`windows-collections 0.3.2`, `windows-future 0.3.2`, `windows-numerics 0.3.1`,
and `windows-threading 0.2.1`. Existing package versions are unchanged.
OSV querybatch returned no advisory matches for all nine name/version pairs;
request/result artifacts are in ignored `rust/target/job-osv-{query,result}.json`.
This is a delta scan, not a fresh full-lockfile RustSec audit or evidence that
GitHub alerts have closed. The outstanding maintenance notices below remain.

## Outstanding maintenance risks

### Follow-up: unused YAML/plist loaders removed (2026-11-13)

On the `2133edd` baseline, CLI code uses only `SyntaxSet::load_defaults_newlines`,
`ThemeSet::load_defaults` and in-memory highlighting. Explicit syntect features
now retain `default-syntaxes`, `default-themes` and `regex-onig`, without source-file
YAML/plist loaders. The lock delta removes **only** `yaml-rust 0.4.5`,
`linked-hash-map 0.5.6`, `plist 1.10.3`, `quick-xml 0.42.0` and `time-macros 0.2.32`;
no package is added, no retained registry version/checksum is changed.
Thus **RUSTSEC-2024-0320 is removed from this lockfile**, not ignored or accepted.
The earlier five-warning audit remains historical evidence, not a current scan.

Both platforms' workspace tests, strict Clippy and fmt pass on Rust 1.100.0.
A new renderer regression verifies that embedded Rust/C#/YAML grammars still
highlight complete input and the selected built-in theme exists. Removing the
YAML loader does not remove embedded grammar copyrights or bincode dumps.
Evidence: ignored `followup-lock-and-assets.log`, `followup-path-*.log` and
`release-package-*-followup-worktree-v5.log`.

A **fresh authenticated full-lock audit** on
`eac8a0c9e7c1dd8b2e15d38b51aef0a0881e8fa5`, first-attempt
[run 43427380354](https://github.com/baseless1119/Toy/actions/runs/43427380354),
confirms 491 lockfile dependencies, **zero vulnerabilities, four unmaintained**,
`ignore=[]`, RustSec DB `4ef2df8e806a65e2f1ecc14f56f51249062b23d6`.
The exact warning IDs are the four rows below; `yaml-rust` is absent.
Evidence: `followup-fresh-audit.{json,log}` and downloaded audit job output.
The audit jobs passed but that workflow **failed** on the new Windows JSONL
fixture-cleanup assertion (39/40). Its low-level cleanup error was discarded,
so the specific OS failure/handle owner remains unknown. The follow-up keeps
the deletion assertion, initializes the live host, drains normal EOF using the
existing bounded finish, and prints future cleanup OS errors; it does not
claim to reconstruct that failure or the older session-save failure.
No advisory/lockfile/registry package change is needed for that test-only fix.

### Follow-up: native-root WebSocket migration (2026-11-13)

The Feishu transport moves from tokio-tungstenite 0.23.1 / tungstenite 0.23.0 /
rustls-native-certs 0.7.3 to the published 0.30.0 / 0.30.0 / 0.8.5 releases.
`rustls-pemfile 2.2.0` and **RUSTSEC-2025-0134 are removed from the lockfile**,
not ignored. This is a real dependency migration, unlike the earlier loader-only
pruning. Its graph adds 12 and removes 9 registry package/version identities;
retained identities keep their published checksums. The lockfile records the
required SHA-1/digest and platform-certificate dependencies; no manual lock pruning.

Native Windows/Linux certificate roots and SSL_CERT_FILE / SSL_CERT_DIR selection
remain enabled; there is no WebPKI-only switch or insecure certificate verifier.
The newer upstream connector can continue after partial certificate-load errors.
Toy explicitly constructs its native-root connector instead, rejecting all reported
load errors and empty/unusable root sets before connecting. TLS still verifies
issuer, hostname and validity. Multi-directory SSL_CERT_DIR handling is supplied
by rustls-native-certs 0.8; this is not a claim of byte-identical loader diagnostics
or every enterprise/platform trust policy. HTTP endpoint acquisition is unchanged.

Five transport tests include six exact isolated TLS child probes: trusted local CA
succeeds, unrelated CA and hostname mismatch fail, missing/empty/partially malformed
root sources fail closed. A real loopback WebSocket checks binary protobuf ACK,
heartbeat service ID, ignored text, control-ping/pong, close, invalid protobuf and
the original 16 MiB frame limit. The test-only leaf/key are documented under
`rust/crates/feishu-bridge/src/ws/fixtures/README.md`; no OS trust store is modified.
These are local transport regressions, not Feishu tenant/delivery acceptance.

Rust 1.100.0 Windows/Linux workspace tests, strict all-target Clippy and fmt pass.
Initial test-server TLS close_notify and Clippy failures are retained and fixed,
not retried away or suppressed. Clean-source/package/first remote results are
recorded separately in ignored `rust/target/websocket-native-*` evidence.
The first exact-SHA [run 43490948861](https://github.com/baseless1119/Toy/actions/runs/43490948861)
for `3a528d509453bffa7abc491e86e9c72c6e167cec` independently confirms a fresh
494-dependency full-lock audit: zero vulnerabilities, three unmaintained warnings,
ignore=[]. Linux and both security jobs passed. Overall CI failed: Windows Feishu
41/41 passed, but the existing runtime shell-root PowerShell fixture exceeded its
unchanged ten-second ready deadline (146/147); Windows Clippy did not run. No rerun
was requested. A separate test-only slice replaces its timed PowerShell fixture
with an exact native test-executable ready/release handshake, preserving the shell
liveness assertion and deadline; it does not claim to recover that missing stderr
or fix a demonstrated production root cause.

### Historical remaining risk decisions (before the current migration)

At this earlier baseline, the three packages below were **not fixed**, ignored, or reclassified as
vulnerabilities. They have no patched version in their advisory ranges and
require upstream migrations. The following is a technical recommendation, **not
maintainer acceptance**; public distribution remains blocked pending a decision:

| Package | Advisory | Current dependency path / follow-up |
| --- | --- | --- |
| bincode 1.3.3 | RUSTSEC-2025-0141 | CLI syntect built-in serialized syntax/theme assets. Current CLI has no external dump-loading entry point; switching to wincode/postcard is not wire-compatible with these assets. Migrate syntect/asset format as a reviewed slice, not a package alias. |
| paste 1.0.15 | RUSTSEC-2024-0436 | Lockfile route is wgpu-hal → metal → paste. Inverse cargo-tree finds no active path on either supported Windows/Linux target. Still a full-lockfile maintenance warning; do not delete lock entries by hand or claim all-target absence. Review upstream graphics migration. |
| ttf-parser 0.25.1 | RUSTSEC-2026-0192 | GUI epaint → ab_glyph → owned_ttf_parser. Font parsing remains required for GUI text. A maintained backend such as skrifa requires upstream renderer integration and real CJK/emoji/window validation; do not disguise it as a patch-level drop-in. |

No advisory IDs are added to an ignore list. RustSec audit remains visible in CI;
maintenance notices must be reviewed rather than treated as a clean bill of health.

## Continuous checks

`.github/workflows/rust.yml` runs:

- Linux and Windows workspace tests and strict workspace Clippy against the locked graph.
- Rustfmt checks on both platforms.
- RustSec `audit-check` on pushes, pull requests, weekly schedules and manual runs.

Local checks (run from repository root):

```text
cargo fmt --manifest-path rust/Cargo.toml --all -- --check
cargo test --manifest-path rust/Cargo.toml --workspace --locked
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets --locked -- -D warnings
```

The advisory job depends on live advisory database availability; network/database
failures must not be interpreted as a successful security scan.
