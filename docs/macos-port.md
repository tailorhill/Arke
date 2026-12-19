# Arke macOS (Apple Silicon) — port plan

As of 2026-12-19, the native arm64 browser runs on a physical Mac. It supports initial local file
operations as described below. This is an unofficial fork of [Koimsurai/Arke](https://github.com/Koimsurai/Arke).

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

Native file launch, clipboard files, archive navigation, direct server connections, whole-computer
indexing, integration helpers and release updates are unavailable. The sidebar can browse a mounted
volume. Package directories currently open as directories, Finder aliases lack special handling,
and displayed file timestamps use UTC.

## First local file operations

The existing Explorer actions create directories, create empty files and rename individual items
on local filesystems. Command+Shift+N creates a folder. The app runs operations on its file-operation
worker and updates the listing through its existing completion and watching paths.

Darwin pins the parent directory and performs operations relative to that descriptor. The parent
must be a real local directory. Creation uses exclusive filesystem primitives and rename uses
`RENAME_EXCL`, so a conflicting directory entry survives a race. A renamed symlink remains a
symlink, and the filesystem handles case and Unicode normalization. A volume without exclusive
rename support returns an error. Cancellation is checked before performing the operation.

Copy, move between directories, batch rename, creation from a template, trash, restore and undo
remain pending. Explorer and Properties still use the shared Windows name validator, which is more
restrictive than the native backend. The next M2 slice is reference copy and move with metadata
verification and an exclusive destination commit. Cross-volume removal needs its own failure and
cancellation tests.

### Native verification of local file operations

Revision `186c8fcf` adds tests for exclusive creation and rename, competition for a destination,
symbolic links, case and normalization changes on APFS, invalid path components, permission
denials and cancellation. The GPUI test runs the real macOS shell on a disposable directory. It
creates a folder with Command+Shift+N, creates a text file from the menu, renames a folder and a
file, keeps both contents after a hidden-name collision, and verifies that the unsupported
Move to New Folder command leaves the directory unchanged.

```bash
cargo fmt --all -- --check
cargo check --offline --locked --target aarch64-apple-darwin -p arke-app -p arke-platform \
  --all-targets --features gpui_platform/runtime_shaders
cargo clippy --offline --locked --target aarch64-apple-darwin -p arke-app -p arke-platform \
  --all-targets --features gpui_platform/runtime_shaders -- -D warnings
cargo test --offline --locked --target aarch64-apple-darwin -p arke-platform --lib
cargo test --offline --locked --target aarch64-apple-darwin -p arke-app --lib \
  --features gpui_platform/runtime_shaders -- macos_browses_and_mutates_disposable_fixture \
  macos_shell_refuses_unported_file_operations source_checks tests_commands \
  background_menu_new_text_file_and_more_options texts::tests::every_text_comes_out_as_written \
  bench_window::occluded_grid_benchmark_writes_error_and_closes_window --test-threads=4
cargo test --offline --locked --target aarch64-apple-darwin -p arke-app --lib \
  --features gpui_platform/runtime_shaders -- --test-threads=4
```

Formatting, check and strict Clippy passed. The platform run passed 48 tests with six ignored.
The focused app run passed 49 with five ignored. The full app run passed 1,819, failed 82 and
ignored 736. The 17 failures absent from the previous broad run all passed in a serial retry.
The Windows app cross-check stopped at the missing Windows SDK header `assert.h`. Windows and
Linux CI results for the local revision are pending.

The physical release smoke test ran the arm64-only executable with deployment target 12.0 and SDK
27.3. In the native window, Command+Shift+N created a folder, the context menu created an empty
text file, and inline rename changed both a folder name and a text file name. The disposable
fixture had exactly the expected entries afterward. The existing and renamed files held their
original contents.

### Reference timings for the first local operations

The physical Mac15,10 with M3 Max, 36 GiB RAM and macOS 27.2.1 (26B131) ran revision `186c8fcf`
with Rust 1.100.0. The internal case-insensitive APFS volume was on AC power in mode 0, without a
recorded thermal warning. The synthetic fixture contents match the earlier window runs.

An optimized native harness called the same `arke_platform::macos::file_ops::run` entry point as
the app with opt-level 3, fat LTO and one codegen unit. Each parent folder had the indicated
number of existing entries. Ten measured batches after one warmup each ran 100 calls per
operation. The measurements include the platform call through completion. Fixture creation,
content validation and test-item cleanup are outside the measured interval. The harness verified
the bytes after each rename and the original directory entry count after each case. Its peak RSS
for both cases was 5.92 MiB.

| Existing entries | Create folder median / p95 (µs) | Create empty file median / p95 (µs) | Rename median / p95 (µs) |
|---:|---:|---:|---:|
| 10,000 | 57.46 / 89.38 | 52.81 / 85.17 | 63.31 / 100.29 |
| 100,000 | 55.12 / 79.96 | 51.60 / 77.04 | 58.85 / 90.71 |

```bash
cargo build --offline --locked --release -p arke-app --bin arke --target aarch64-apple-darwin \
  --features gpui_platform/runtime_shaders --jobs 8
python3 tools/bench-macos.py target/aarch64-apple-darwin/release/arke \
  --counts 10000 100000 --modes list startup scroll scroll-grid --rounds 10 --timeout 60
python3 tools/bench-macos.py target/aarch64-apple-darwin/release/arke \
  --counts 100000 --modes startup scroll scroll-grid --rounds 10 --timeout 60
python3 tools/bench-macos.py target/aarch64-apple-darwin/release/arke \
  --counts 10000 100000 --modes list --rounds 10 --timeout 60
```

The app suite started with 57.53 GiB free and load averages of 4.03 / 4.61 / 4.39. It completed
both headless listing cases and all 10k cases. AppKit visibility loss explicitly interrupted
the fifth 100k detail-scroll trial and the 100k grid warmup. The follow-up completed all ten
trials in all three 100k window modes. The scroll modes below had zero intervals over 33.4 ms
across 12,000 samples. Frame p95 is the median of the per-trial p95 values.

| Files | Process to complete listing median / p95 (ms) | Details frame p95 / max (ms) | Grid frame p95 / max (ms) | Startup peak RSS median / p95 (MiB) |
|---:|---:|---:|---:|---:|
| 10,000 | 291.82 / 301.38 | 8.59 / 14.87 | 8.45 / 17.80 | 109.34 / 109.81 |
| 100,000 | 547.38 / 570.52 | 8.44 / 16.83 | 9.63 / 18.70 | 139.54 / 141.00 |

The 100k process-to-first-frame series was slower than the previous standalone run. A matched
control paired `186c8fcf` with `4febcca4`, the pre-mutation reference from the earlier
LaunchServices investigation, alternating their order for ten pairs per size. Their median and
p95 times from launch request to first draw and complete listing differed by at most 3.1%.

The standalone headless repeat recorded direct list and sort at 19.55 / 24.00 ms for 10k and
230.55 / 246.50 ms for 100k (median / p95). Peak process RSS p95 was 12.52 and 165.09 MiB.
DirService p95 exceeded the previous standalone run in both sizes. A same-session headless
control paired both revisions on the same fixtures, one warmup per revision and ten measured
pairs per size with alternating order. Direct list, DirService and peak RSS differences stayed
within 5.5% for both median and p95.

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

## First native verification

`file` and `lipo -archs` reported a single arm64 Mach-O slice on the physical Mac. `vtool -show-build`
reported macOS 12.0 as the minimum and SDK 27.3. The first release launch drew the listing without
text. Enabling GPUI's macOS `font-kit` feature restored Core Text rendering. In the next optimized
build, a disposable fixture opened in the native window with seven visible entries and one hidden.
Manual checks covered folder and symlink navigation, Back, selection, reverse name sort, Unicode
name search, visibility of the dotfile, an `Access denied` message, refusal to create a folder, and
clean shutdown after closing the final tab. The disposable app bundle used for window inspection
was only a test launcher.

```bash
cargo fmt --all -- --check
cargo clippy --offline --locked --target aarch64-apple-darwin -p arke-app --all-targets \
  --features gpui_platform/runtime_shaders -- -D warnings
cargo clippy --offline --locked --target aarch64-apple-darwin -p arke-core -p arke-platform \
  --all-targets -- -D warnings
cargo test --offline --locked --target aarch64-apple-darwin -p arke-app --lib \
  --features gpui_platform/runtime_shaders -- macos_browses_fixture source_checks tests_commands \
  bench_list::tests volume_lookup the_hidden_hint_names_the_key_it_has_now --test-threads=4
cargo test --offline --locked --target aarch64-apple-darwin -p arke-core -p arke-platform \
  --lib macos_
cargo test --offline --locked --target aarch64-apple-darwin -p arke-platform --lib
cargo test --offline --locked --target aarch64-apple-darwin -p arke-core --lib \
  service::tests::real_fs_ --test-threads=1
cargo check --offline --locked --target x86_64-pc-windows-msvc -p arke-core
```

Formatting and strict Clippy passed. The focused app run passed 50 tests and skipped five
Windows-path tests. The macOS core/platform filter passed six tests. The platform suite passed 38
with six ignored. Both live FSEvents tests passed outside the command sandbox, which blocks the
FSEvents service. Windows core cross-check passed. Adding `-p arke-platform` to that Windows check
stopped at a C dependency because the Windows SDK headers were unavailable. The fork had no CI
run for the local branch revision.

The broad app run passed 1,816 tests, failed 83 and skipped 736 before the final hidden-key hint
test correction. Failures included sandbox-denied loopback tests, tests for unavailable platform
features, and unclassified cases. The serial core run passed 547, failed three and skipped 163,
with two live watcher tests run separately outside the sandbox. The core failures were the archive
case-collision test on case-insensitive APFS and two type-name tests that passed in fresh processes.
The optional `arke-indexd` and video host were outside the macOS browse build. Windows/Linux CI
still needs to run on the change.

## First benchmark on physical Apple Silicon

```bash
cargo build --offline --locked --release -p arke-app --bin arke --target aarch64-apple-darwin \
  --features gpui_platform/runtime_shaders
python3 tools/bench-macos.py target/aarch64-apple-darwin/release/arke \
  --modes list startup scroll scroll-grid
```

The runner creates deterministic 10,000- and 100,000-file fixtures under the system temporary
directory. It uses four filename patterns and small text files, with 1% synthetic 32×24 PNGs. Each
workload warms up once before ten measured trials, with a fresh process for every trial. Filesystem
and Metal driver caches stay warm. The runtime shader path still compiles Metal shaders when the
process starts. The harness requires an exact listing count in each run and isolates application
state per trial.

GUI timings use Arke's GPUI draw callbacks. Display presentation and time to first interactive
input require a separate measurement. The scroll modes collect 300 intervals at 30 list rows or
two grid rows per step. The list records row-build timing and the grid records frame intervals.
Headless `list` measures a direct enumeration and sort, then runs the shared `DirService` eleven
times in the same process. Its per-process service medians are summarized across the measured
processes. Peak process RSS comes from Darwin `wait4`.

2026-12-19, revision `9505f947`. MacBook Pro `Mac15,10`, Apple M3 Max with 14 CPU cores and 36 GB
RAM, macOS 27.2.1 (26B131), Xcode and SDK 27.3, Rust 1.100.0 and GPUI 0.3.14. The fixtures ran on
internal case-insensitive APFS with 30.33 GiB free and initial load averages of 9.26 / 12.38 / 12.93.
AC power was reported in power mode 0 with the battery discharging. No thermal or performance
warning was recorded before the runs. Fixture totals were 355,800 and 3,558,000 bytes respectively.

Each cell shows median / p95 across ten trials. The list peak is for the process covering all
eleven service repetitions. GUI startup peak includes GPUI initialization and the completed listing.

| Files | Direct list + sort (ms) | DirService first entries (ms) | DirService complete (ms) | Headless peak RSS (MiB) |
|---:|---:|---:|---:|---:|
| 10,000 | 20.65 / 21.30 | 20.15 / 22.20 | 20.15 / 22.20 | 12.39 / 15.20 |
| 100,000 | 223.90 / 263.60 | 227.30 / 237.20 | 227.30 / 279.80 | 165.02 / 165.11 |

| Files | Process to first frame (ms) | Process to first displayed entries (ms) | Process to complete listing (ms) | Startup peak RSS (MiB) |
|---:|---:|---:|---:|---:|
| 10,000 | 146.83 / 158.60 | 220.20 / 233.72 | 220.20 / 233.72 | 110.45 / 111.22 |
| 100,000 | 145.71 / 155.94 | 381.94 / 400.44 | 440.24 / 450.44 | 137.40 / 137.75 |

The scroll columns for p50, p95 and p99 give medians of the trial percentiles. The long-interval
count and worst interval use all recorded samples.

| Workload | Files | Frame interval p50 / p95 / p99 (ms) | Intervals over 33.4 ms | Worst interval (ms) | Peak RSS median / p95 (MiB) |
|---|---:|---:|---:|---:|---:|
| Details list | 10,000 | 8.33 / 8.44 / 8.52 | 0 of 3,000 | 17.83 | 112.77 / 113.28 |
| Details list | 100,000 | 8.33 / 8.46 / 9.02 | 0 of 3,000 | 10.32 | 138.85 / 139.12 |
| Large-icon grid | 10,000 | 8.33 / 8.46 / 8.56 | 3 of 3,000 | 7,734.38 | 111.66 / 112.50 |
| Large-icon grid | 100,000 | 8.34 / 21.44 / 33.59 | 325 of 3,000 | 21,789.56 | 138.27 / 139.12 |

The original grid run produced frame intervals but the runner incorrectly required details-list
row-build samples. After correcting that expectation, `--modes scroll-grid` was rerun on the same
binary. The 10k rerun recorded multi-second intervals in trials 1 and 3. No image thumbnails were
reported loaded in the grid, so these runs measure scrolling with generic icons.

The first corrected 100k grid run finished four trials before trial 5 hit the 60-second timeout.
Those 1,200 recorded intervals had a worst case of 8.59 ms. A separate
`--counts 100000 --modes scroll-grid` repeat completed all ten trials and is the 100k grid row in
the table. The first corrected run started at 7.01 / 10.74 / 12.23 load with 30.40 GiB free. The
repeat started at 5.27 / 8.39 / 11.00 load with 29.81 GiB free. A process sample after the longest
pause in the repeat showed resumed Metal display-link callbacks, GPUI draws and normal exit. The
pinned GPUI backend stops the display link when AppKit reports the window occluded. The reproduction
below captures that transition during a new timeout on the same host.

After rebuilding `4febcca4`, the 100-file headless smoke check passed and the first GUI smoke
warmup hit a 20-second timeout. A diagnostic retry and a standard rerun with
`--counts 100 --modes startup --rounds 1 --timeout 20` both displayed all 100 entries and exited
normally. These smoke checks are outside the timed baseline above.

## Grid pause reproduction and correction

On the physical M3 Max, the same ARM64 executable from `4febcca4` completed one of eight direct
100k grid trials with a 20-second deadline. Executing it directly from a temporary `.app` completed
zero of four trials with a 12-second deadline. LaunchServices (`open -n -W`) started the same bundle
and completed both 12-second trials with all 300 frame intervals. Each LaunchServices trial had
a p95 of 8.67 ms and zero intervals over 33.4 ms.

A separate direct trial with an independent 100 ms AppKit/GPUI trace captured the transition about
2.8 seconds into the run. AppKit dropped its occlusion visibility flag while the window remained
ordered in, unminimized and on the active Space. The app became inactive. GPUI reported the window
hidden and detached its `CAMetalDisplayLink` with a dirty frame and one pending frame callback.
The frame log stopped. The trace timer continued until the 12-second timeout. A mid-pause process
sample found the main thread in AppKit's event wait. These observations identify the visibility
transition that stopped frame delivery in the reproduced hang.

The runner now uses an isolated temporary bundle and starts a fresh process through LaunchServices
for every window trial. The native app treats visibility loss after the first benchmark
frame as an interrupted measurement. Darwin supplies the actual GUI process start, peak RSS and
CPU time at report creation. Launch request to first draw is reported separately. The headless
list runner still measures the direct child with `wait4`.

For diagnosis, set `ARKE_MAC_FRAME_TRACE` to a new file in a disposable directory. This writes
AppKit visibility, GPUI frame demand and Metal display-link state as JSON lines. Set `ARKE_FRAME_LOG`
to a separate file for the matching GPUI frame log. Use both in diagnostic runs outside the timing
matrix. A post-fix 100k diagnostic run under LaunchServices showed `Visible` and an attached
`CAMetalDisplayLink` in all 26 window samples. It finished with 300 intervals and a worst interval
of 8.75 ms.

### Benchmark rerun on Apple Silicon

```bash
cargo build --offline --locked --release -p arke-app --bin arke --target aarch64-apple-darwin \
  --features gpui_platform/runtime_shaders --jobs 8
python3 tools/bench-macos.py target/aarch64-apple-darwin/release/arke \
  --counts 10000 100000 --modes list startup scroll scroll-grid --rounds 10 --timeout 60
```

2026-12-19, revision `7831774d`. The release binary was a single arm64 Mach-O slice with deployment
target 12.0 and SDK 27.3. Measurements used the same M3 Max, 36 GiB RAM, macOS 27.2.1 (26B131), Rust
1.100.0 and GPUI 0.3.14 as the first benchmark. Internal case-insensitive APFS had 26.78 GiB free.
The host was charging on AC power in mode 0, with starting load averages of 3.18 / 3.86 / 6.12 and no
recorded thermal or performance warning. The fixture had 355,800 bytes with 100 synthetic PNGs at
10k and 3,558,000 bytes with 1,000 PNGs at 100k. Each case used a fresh process for its warmup and
ten measured trials, with warm filesystem and Metal caches. The full matrix completed all 80 timed
trials with exact listing counts and no timeouts. An initial 1,000-file smoke run also passed in
all four modes.

Headless list and startup cells show median / p95 across ten trials. Process start is the Darwin
timestamp. Frame and listing times measure GPUI draws. Peak RSS is for the full list trial or for
the window process through report generation.

| Files | Direct list + sort (ms) | DirService first entries (ms) | DirService complete (ms) | Headless peak RSS (MiB) |
|---:|---:|---:|---:|---:|
| 10,000 | 19.50 / 21.10 | 17.90 / 18.40 | 17.90 / 18.40 | 12.40 / 12.45 |
| 100,000 | 219.10 / 241.40 | 219.05 / 228.50 | 219.05 / 228.50 | 165.01 / 165.08 |

| Files | Launch request to first frame (ms) | Process to first frame (ms) | Process to first entries (ms) | Process to complete listing (ms) | Startup peak RSS (MiB) |
|---:|---:|---:|---:|---:|---:|
| 10,000 | 261.16 / 284.86 | 228.91 / 243.05 | 277.78 / 301.35 | 277.78 / 301.35 | 108.55 / 108.75 |
| 100,000 | 233.21 / 242.79 | 201.97 / 209.32 | 437.32 / 447.82 | 503.89 / 517.00 | 139.17 / 139.91 |

Frame percentiles are medians of the per-trial percentiles. The long-interval count and worst
interval use all 3,000 samples in each workload. The grid reported zero loaded thumbnails and
measured generic icons.

| Workload | Files | Frame interval p50 / p95 / p99 (ms) | Intervals over 33.4 ms | Worst interval (ms) | Peak RSS median / p95 (MiB) |
|---|---:|---:|---:|---:|---:|
| Details list | 10,000 | 8.33 / 8.46 / 8.53 | 0 of 3,000 | 9.25 | 115.00 / 115.62 |
| Details list | 100,000 | 8.33 / 8.45 / 8.55 | 0 of 3,000 | 10.13 | 140.94 / 142.19 |
| Large-icon grid | 10,000 | 8.33 / 8.47 / 8.53 | 0 of 3,000 | 14.87 | 113.80 / 114.55 |
| Large-icon grid | 100,000 | 8.33 / 8.48 / 9.29 | 0 of 3,000 | 11.55 | 140.16 / 140.47 |

Startup exceeded the investigation thresholds against the original direct-launch baseline. The
follow-up used both binaries in temporary bundles with LaunchServices, the same fixture for each
pair, one warmup per binary and ten measured pairs per size with alternating order. Times below
use the wall clock immediately before requesting launch and the draw timestamps from the reports.
The same-launch medians and p95 differed by less than 2% across both draw milestones.

| Files | Launch to first frame, `4febcca4` (ms) | Launch to first frame, `7831774d` (ms) | Launch to complete listing, `4febcca4` (ms) | Launch to complete listing, `7831774d` (ms) |
|---:|---:|---:|---:|---:|
| 10,000 | 222.74 / 235.84 | 226.24 / 236.33 | 273.81 / 284.04 | 274.15 / 287.23 |
| 100,000 | 227.14 / 237.18 | 227.47 / 236.62 | 538.58 / 551.46 | 537.09 / 550.02 |

### Tests for the benchmark correction

```bash
cargo fmt --all -- --check
cargo check --offline --locked --target aarch64-apple-darwin -p arke-app -p arke-platform \
  --all-targets --features gpui_platform/runtime_shaders
cargo clippy --offline --locked --target aarch64-apple-darwin -p arke-app -p arke-platform \
  --all-targets --features gpui_platform/runtime_shaders -- -D warnings
cargo test --offline --locked --target aarch64-apple-darwin -p arke-platform --lib
cargo test --offline --locked --target aarch64-apple-darwin -p arke-app --lib \
  --features gpui_platform/runtime_shaders -- macos_browses_fixture source_checks tests_commands \
  bench_list::tests volume_lookup the_hidden_hint_names_the_key_it_has_now \
  mac_scroll_modes_record_the_same_number_of_frames \
  occluded_grid_benchmark_writes_error_and_closes_window --test-threads=4
cargo test --offline --locked --target aarch64-apple-darwin -p arke-app --lib \
  --features gpui_platform/runtime_shaders -- --test-threads=4
```

Formatting, check and strict Clippy passed. Platform tests passed 39 with six ignored. The focused
app tests passed 52 with five ignored, including the GPUI regression test that hides a scrolling
grid, checks the explicit error report and verifies the window closes. On the physical Mac,
covering only the isolated 10k grid window produced the expected interruption report 1.69 seconds
after the launch request. The broad app suite passed 1,815, failed 85 and skipped 736. Of the 24
failures absent from the previous broad run, 16 passed in a serial retry. The other eight failed
again in the serial retry and in a fresh build of the pre-fix revision `5277defc` run with the
same test filters. Windows/Linux CI remains pending for the local revision.

## Status log

- 2026-12-19 — Fork and Apple Silicon branch initialized. Repository architecture/readiness inspected and planning docs added. No native build, functional port, performance results, or release yet.
- 2026-12-19 — The initial `cargo check -p arke-app --target aarch64-apple-darwin` reached the upstream Windows-only build guard. `ARKE_UNPORTED=1` then reached GPUI's Metal shader build and failed because `xcrun metal` reported a missing Metal Toolchain. Xcode downloaded the component, but `xcrun metal` still reported it missing and Xcode rejected importing the raw asset. `cargo check --offline -p arke-app --target aarch64-apple-darwin --features gpui_platform/runtime_shaders` reached a successful native check without the probe.
- 2026-12-19 — `9505f947` added the native local browser and repeatable fixtures. Verified the physical ARM64 launch, read-only M1 workflow and the first listing, startup and scroll measurements. `4febcca4` made the unsupported Trash listing explicit and corrected the fixture runner's expectations for grid metrics.
- 2026-12-19 — `7831774d` traced the directly launched benchmark's AppKit visibility loss and Metal display-link detachment. LaunchServices startup and an explicit occlusion error replaced the unreliable launch path. Both grid fixtures completed all ten measured runs with zero draw intervals over 33.4 ms.
- 2026-12-19 — `186c8fcf` enabled local folder and empty file creation and single-item rename. Verified exclusive names, permission errors, cancellation, and symlink handling with native and GPUI fixtures. Verified the three operations in the physical arm64 release window and measured their APFS reference timings.
