# Arke macOS (Apple Silicon) — port plan

Status: planning only, 2026-12-19. Goal: a fast, reliable native Mac edition, with no Intel or emulation requirements. This is a fork of [Koimsurai/Arke](https://github.com/Koimsurai/Arke), not an official upstream release.

## Baseline and known porting seams

The inspected v0.14 workspace contains `arke-core` (directory model, sorting, index, archives), `arke-formats`, `arke-remote`, `arke-lang`, `arke-ui` (GPUI), `arke-app`, `arke-platform` and `arke-indexd`. Use existing APIs rather than building duplicate file managers. Upstream documents the separation in [architecture.md](architecture.md). Linux has an existing port/preview which is a useful reference, not a Mac backend.

Observed starting points: `crates/app/src/platform.rs` chooses Windows or a non-Windows port; Linux has `platform/linux.rs`, other systems use `platform/unported.rs`. `crates/platform/src/lib.rs` has Windows and Linux modules. `crates/app/build.rs` gates other systems behind `ARKE_UNPORTED`. The current toolchain is pinned to 1.100.0 and requests a Windows target; inspect this before native setup and preserve pinning/Windows support where possible. Workspace manifests pin GPUI snapshots and local vendor patches. The index service has Windows and Linux-specific dependencies. These observations are from the repository, not a successful Mac build.

Do not rename the entire source tree or remove upstream platform support. Stay mergeable; keep macOS product builds ARM64-only. Reassess the lowest supported macOS version from GPUI, Xcode SDK and needed APIs during M0, record it as a decision (not a guessed deployment promise).

## Milestones and acceptance

| Milestone | Work | Evidence required to close |
|---|---|---|
| M0 — native build | Read build scripts, manifests, cfg paths, GPUI patches and helper binaries. Inventory unsupported services; try a minimally scoped native compile with the documented probe if needed. Decide deployment target. | Host/SDK/toolchain/architecture recorded; actual native check command and diagnostics; runnable Mac build path, no Windows-only linker deps. |
| M1 — browse | Native GPUI/Metal window; Mac platform facade + Shell subset; home/Documents/test path navigation, list/sort/filter, tabs, select; hidden files, volumes; no fake success. | Launch on physical Apple Silicon; list/sort fixtures; open and navigate without hang; fast first visible rows; tests for error/stale results; record baseline. |
| M2 — safe operations | Copy, move, rename, mkdir, trash/restore where supported, conflicts, undo, cancellation, progress; non-APFS fallback. Implement/benchmark native bulk listing and APFS clone fast paths only after reference behavior. | Content/metadata parity verified; no partial-source removal; fault-injection/cancellation cases; same-volume clone vs actual copy distinct; benchmark vs reference and Finder for matching semantics. |
| M3 — index | Scoped initial crawl, compact reusable index, persist atomic checkpoint, FSEvents incremental refresh and reconciliation, bounded IO/memory. Evaluate Spotlight optional integration. | Fixture search recall/correctness, rename/delete/restart/event gap tests; 100k and 1M incremental and full-scan measurements; permission and mount handling. |
| M4 — Mac experience | Native shortcuts, menus, pasteboard, drag/drop, icons and thumbnails, Quick Look, ImageIO/video integration, Finder interoperability, dark mode and VoiceOver; keep network and archive features. | Actual manual use and integration tests; no main-thread stalls; cancellation and permission behavior; track unsupported feature matrix. |
| M5 — distribution | Native .app with distinct fork bundle identity, Info.plist, icons, explicit deployment target, helper packaging; local ad-hoc signing for testing, later Developer ID/notarization if authorized. Disable upstream update/release channel; separate opt-in verified channel if needed. | App structure, Mach-O ARM64, clean-machine launch/security checks; only publish with owner approval; source/notice and corresponding source obligations checked. |
| M6 — optimization | Profile on physical M-series with Instruments (Time Profiler, Allocations, System Trace, Metal System Trace), optimize only measured hotspots; repeat full benchmark matrix. | Reproducible before/after reports; no unresolved regressions; real feature and reliability checks. |

Prioritize M0/M1 before adding all features. Avoid a "stub-only" milestone: once a window runs, actual folder listings are required. No claim of completion until native verification. Keep a small status section updated below.

## Candidate native APIs (verify on target SDK before implementing)

| Concern | Approach |
|---|---|
| Directory enumeration | Baseline std/POSIX; evaluate `getattrlistbulk` with bounded aligned buffers, parsers checking each record and missing returned attributes. Fallback for unsupported FS/error cases without duplicate rows. |
| Copy/move | Benchmark `clonefile` or `copyfile`/appropriate native APIs, with no-clobber semantics and fallback; preserve required metadata and symlink handling. APFS clones share blocks until changes: not equivalent to physical transfer. |
| Directory watching | FSEvents (persistent IDs per appropriate stream; handle dropped events, must-scan-subdirs and volume identity; debounce bursts and reconcile). Fine-grained watcher where needed. |
| Search | Existing Rust structures, mmap only with validated version/checksums/bounds and atomic replacement; prioritize matching responsiveness; index selected locations, respect permissions/online status. No direct APFS disk parsing. |
| Native shell | NSWorkspace/LaunchServices, FileManager trash, native URL/file metadata conversion, mount notifications, native pasteboard and file promises. Prefer public APIs, AppKit calls on correct thread. |
| Previews | Lazy thumbnail work, QuickLookThumbnailing/Quick Look, ImageIO and AVFoundation if applicable; control cache, cancel stale tasks, guard against unsupported formats. |
| UI | GPUI native Metal; 60/120 Hz where device/display supports; Cmd shortcuts, native title-bar affordances, scrolling and VoiceOver. |

Use target-confined Rust dependencies, for example libc and objc2 family after validating their actual versions/features/licenses; no unnecessary second UI stack. Conventional layout proposed, adjust to real seams: `crates/platform/src/macos.rs`, `macos/{directory,copy,trash,volumes,watch,thumbnailer}.rs`, app glue `crates/app/src/platform/macos.rs` and index backend under `crates/indexd`. Use `crates/platform/src/paths.rs` to centralize application data under user Library directories (Application Support/Caches/Logs as appropriate). FFI must preserve ownership and lifetime semantics.

## Native development build

Use the pinned Rust 1.100.0 toolchain, full Xcode, and its Metal Toolchain for precompiled shaders.
The app's build script accepts `aarch64-apple-darwin` directly and stamps macOS builds as development
builds with an empty release source. The build targets macOS 12.0 by default to match the Metal
shader target in `gpui-pre-apple` 0.3.14. Runtime compatibility with older supported OS versions
still needs physical testing.

```bash
cargo fmt --all -- --check
cargo check --locked -p arke-app --target aarch64-apple-darwin
cargo build --locked --release -p arke-app --bin arke --target aarch64-apple-darwin
file target/aarch64-apple-darwin/release/arke
lipo -archs target/aarch64-apple-darwin/release/arke
vtool -show-build target/aarch64-apple-darwin/release/arke
```

If Xcode cannot invoke its optional Metal compiler, append `--features gpui_platform/runtime_shaders`
to the Cargo check, test, clippy, and build commands. GPUI then compiles the shaders through Metal at
application startup. Record the shader mode alongside startup measurements. These are unofficial
fork builds. [Apple's Metal Toolchain installation instructions](https://developer.apple.com/documentation/xcode/downloading-and-installing-additional-xcode-components)

## First local browsing slice

The Apple Silicon build opens the shared GPUI workspace with a native title bar and Core Text.
It uses the shared virtualized views and directory service for sorting, filtering, navigation,
tabs and selection. macOS streams `read_dir` entries with no-follow metadata and recognizes dot
names and Darwin's hidden flag. A filename outside the shared text model or a metadata permission
error surfaces as a listing failure. A disappearing child is skipped. The mounted-volume snapshot
uses the cached Darwin mount table, and the watcher reconciles FSEvents paths with the requested
directory spelling.

Each directory service can have two active listing workers. A single pending slot holds the latest
navigation and the generation filters stale events. If both workers are blocked in filesystem calls,
the pending listing waits for one to return.

The slice is read-only. File mutations, native file launch, clipboard files, archive navigation,
direct server connections, whole-computer indexing, integration helpers and release updates are
unavailable. The sidebar can browse a mounted volume. Package directories currently open as
directories, Finder aliases lack special handling, and displayed file timestamps use UTC.

## Performance protocol

Performance targets are aspirations, not benchmark results, and apply to a recorded reference machine with internal APFS SSD and fixed fixtures. Establish baseline; revise budgets with owner if not realistic on oldest supported M-series hardware. The goal is to preserve Arke responsiveness and exploit macOS, not match Windows-specific timings on different hardware. Upstream [benchmarks](benchmarks.md) are context, not a Mac baseline.

| Metric / boundary | Initial target (unverified) |
|---|---:|
| Cold app launch: process start to first interactive frame, document cache/boot state | < 500 ms |
| Warm launch: repeat after process exit, first interactive frame | < 200 ms |
| Idle RSS after stabilization (empty view; distinguish helpers and index RAM) | < 100 MB |
| 10k local files: navigation to complete visible sorted list (first rows separately) | < 100 ms |
| 100k local files: same metric | < 500 ms |
| 1M local files | establish baseline for first paint, complete list and peak RAM |
| Query against ready index: input to first correct result | < 50 ms |
| Smooth scrolling/input under indexing/copy | sustain display rate when possible, 60 Hz ≤16.7 ms/frame, 120 Hz ≤8.3 ms/frame; record p95/p99 and missed frames |
| Idle CPU (stable, no active operations) | near 0%, measured |
| Clone-capable and cross-volume copy | fastest correct semantics; record per-mode throughput and elapsed time |

- Use deterministic disposable fixtures (10k, 100k and 1M tiny files; nested small files, mixed sizes, one large file, images and archives, unicode, hidden files, metadata, links). Record exact fixture generation command/seed, counts, byte totals, volume, case sensitivity; use a temp directory outside sync folders; verify sufficient disk space before generating. Never index/trash/remove real user data in automation.
- Reuse upstream `crates/app/src/bench_list.rs`, `bench_index.rs`, `bench.rs` and CLI: `arke [folder] --bench list [--bench-out file]`, `--bench startup|scroll|scroll-grid|index`. Inspect CLI/bench code to verify platform availability and whether headless/list modes measure identical semantics. Index bench may scan disks: **do not run it until restricted to an explicit disposable fixture**. Add scoped modes and test scripts only as necessary.
- Build identical optimized release profiles with native target. Verify binary architecture. Record SHA, Rust/GPUI version, machine model/SoC, RAM, macOS/SDK, battery/power mode, thermal state, volume type, free space and background load. No disabling security or changing global OS settings to inflate numbers.
- Warm runs: at least 10 per workload, fixed input, report median/p95 (p99 when enough samples); use repeat larger samples for robust frame tail latency. Cold startup: clearly define cold process vs cold OS cache; separate conditions, don't flush global caches or mislabel repeated runs. Log startup phases, first row and final listing separately. Record peak RSS/total helper memory and CPU, per-operation result correctness and dropped frames.
- Match semantics when comparing Finder (same source/destination, local vs SMB, clone vs byte copy, conflict rules and metadata). Separate enumeration latency from thumbnails/sort; track both. Use wall time from identical trigger to completion; validate file content and relevant metadata before claiming wins. Use Instruments for CPU/memory/IO/Metal traces; store summarized, anonymized data in repo (not personal file paths). No benchmark based on unrelated Windows hardware is a Mac comparison.
- Establish stable baselines on physical hardware and add regression checks; hosted CI is for correctness/builds and can flag gross trends, not certify latency. Repeat >10% median or >15% p95/peak-memory regressions under controlled settings; investigate and block unexplained reproducible regressions. Document any approved correctness/performance tradeoff. Only tune when a profiler and tests identify a bottleneck.

## Validation matrix

Include compile/check/fmt/clippy and relevant nextest tests on a real arm64 Mac; verify `file` and `lipo -archs`. Preserve upstream compatibility in shared code with Windows/Linux checks. Build tests, unit tests, integration tests against fake/temp files, and manual tests for genuine macOS behavior. Explicitly document if host cannot run GUI, full workspace or helper tools.

Check permission denials, nonexistent/disappearing files, long paths, Unicode normalization and case variants (case-sensitive and case-insensitive volumes if available), symlinks and loops, aliases, packages, empty folders, resource forks/xattrs/ACLs/timestamps and sparse files, no-clobber conflicts, full disk simulation, interrupted operations, cross-volume moves, removable/network volumes, offline servers, search event loss/rename/unmount and stale callbacks. UI must remain responsive if a folder, network endpoint or thumbnail worker stalls. Validate against native API restrictions.

## Status log

- 2026-12-19 — Fork and Apple Silicon branch initialized. Repository architecture/readiness inspected and planning docs added. No native build, functional port, performance results, or release yet.
- 2026-12-19 — The initial `cargo check -p arke-app --target aarch64-apple-darwin` reached the upstream Windows-only build guard. `ARKE_UNPORTED=1` then reached GPUI's Metal shader build and failed because `xcrun metal` reported a missing Metal Toolchain. Xcode downloaded the component, but `xcrun metal` still reported it missing and Xcode rejected importing the raw asset. `cargo check --offline -p arke-app --target aarch64-apple-darwin --features gpui_platform/runtime_shaders` reached a successful native check without the probe.
