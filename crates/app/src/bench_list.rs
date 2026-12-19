//! `arke [folder] --bench list [--bench-out file]`: list and sort a folder headless and report
//! timings and peak memory. It is the CI performance gate's
//! benchmark (`.github/workflows/perf.yml`); no window or GPU is needed.
//!
//! - macOS requires an existing fixture directory and measures its contents as-is.
//! - On other platforms, a supplied folder is filled up to [`ITEMS`] items when it has fewer.
//!   Without one, a fresh folder under `%TEMP%` is used and deleted afterwards.
//! - The listing and the sort are the ones the app uses: [`RealFs::read_dir`] and
//!   [`SortSpec::sort`] (Name, ascending, folders first). Settings, logs and the user's folders
//!   are not touched.
//! - The `service_` lines are the same folder listed by [`DirService`], as a window does it (the
//!   hiding rules, the snapshots of a slow folder, the sort keys), and what giving the list up
//!   again costs. The service runs [`ROUNDS`] times after the direct listing warms the cache.
//! - Output is `key: value` lines, to the launching terminal like `--bench index`, and appended
//!   to `--bench-out` when given.

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arke_core::fs::{Fs as _, RealFs};
use arke_core::sort::SortSpec;
use arke_core::{DirService, IoEvent, ListOptions};

use crate::bench_index::{console, peak_working_set};

/// Items in the benchmark folder.
const ITEMS: usize = 100_000;
/// One folder in this many items.
const FOLDER_EVERY: usize = 10;
/// Threads creating the files.
const WRITERS: usize = 4;
/// Listings through [`DirService`].
const ROUNDS: usize = if cfg!(target_os = "macos") { 11 } else { 9 };

/// Runs the benchmark and returns the process exit code.
pub(crate) fn run(folder: Option<&Path>, out: Option<&Path>) -> ExitCode {
    console::attach();
    #[cfg(target_os = "macos")]
    {
        let defaults = crate::settings::Settings::default();
        arke_core::entry::set_hidden_rules(defaults.hide_dotfiles, defaults.show_protected);
    }
    match measure(folder) {
        Ok(report) => {
            let text = format!(
                "== arke bench list {}\n{}",
                crate::build_info::VERSION,
                report.body()
            );
            console::stdout(&text);
            if let Some(out) = out
                && let Err(err) = append(out, &format!("{text}\n"))
            {
                console::stderr(&format!("error: cannot write {}: {err}\n", out.display()));
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            console::stderr(&format!("error: {err}\n"));
            ExitCode::FAILURE
        }
    }
}

/// Adds `text` to the end of the file at `path`, making it if it isn't there.
pub(crate) fn append(path: &Path, text: &str) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
}

/// What one run measured.
#[derive(Debug, Clone, Copy)]
struct Report {
    items: usize,
    enumerate: Duration,
    sort: Duration,
    /// Highest working set of the process, in bytes, if available.
    peak_working_set: Option<u64>,
    service: ServiceTimes,
}

/// Statistics of [`ROUNDS`] listings through [`DirService`].
#[derive(Debug, Clone, Copy)]
struct ServiceTimes {
    items: usize,
    enumerate: Duration,
    sort: Duration,
    /// From the request to the complete listing.
    total: Duration,
    total_p95: Duration,
    /// From the request to a snapshot with visible entries, when there are any.
    first_entries: Option<Duration>,
    /// Dropping the list, as leaving the folder does.
    free: Duration,
}

impl Report {
    fn body(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let mut s = String::new();
        let _ = writeln!(s, "items: {}", self.items);
        let _ = writeln!(s, "list_enumerate_ms: {:.1}", ms(self.enumerate));
        let _ = writeln!(s, "list_sort_ms: {:.1}", ms(self.sort));
        let _ = writeln!(s, "list_total_ms: {:.1}", ms(self.enumerate + self.sort));
        let _ = writeln!(
            s,
            "peak_working_set_bytes: {}",
            self.peak_working_set
                .map_or(-1, |b| i64::try_from(b).unwrap_or(-1))
        );
        let service = self.service;
        let _ = writeln!(s, "service_items: {}", service.items);
        let _ = writeln!(s, "service_enumerate_ms: {:.1}", ms(service.enumerate));
        let _ = writeln!(s, "service_sort_ms: {:.1}", ms(service.sort));
        let _ = writeln!(s, "service_total_ms: {:.1}", ms(service.total));
        let _ = writeln!(s, "service_total_p95_ms: {:.1}", ms(service.total_p95));
        let _ = writeln!(
            s,
            "service_first_entries_ms: {:.1}",
            service.first_entries.map_or(-1.0, ms)
        );
        let _ = writeln!(s, "service_free_ms: {:.1}", ms(service.free));
        s
    }
}

fn measure(folder: Option<&Path>) -> io::Result<Report> {
    if cfg!(target_os = "macos") {
        let dir = folder.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "pass an existing fixture directory to --bench list",
            )
        })?;
        return time_listing(dir);
    }
    let temp = folder
        .is_none()
        .then(|| std::env::temp_dir().join(format!("arke-bench-list-{}", std::process::id())));
    let dir = folder
        .map(Path::to_path_buf)
        .or_else(|| temp.clone())
        .unwrap_or_default();
    let result = fill(&dir, ITEMS).and_then(|()| time_listing(&dir));
    if let Some(temp) = temp {
        let _ = std::fs::remove_dir_all(temp);
    }
    result
}

/// Lists and sorts `dir` once.
fn time_listing(dir: &Path) -> io::Result<Report> {
    let started = Instant::now();
    let mut entries = RealFs.read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    let enumerate = started.elapsed();
    let started = Instant::now();
    SortSpec::default().sort(&mut entries);
    let sort = started.elapsed();
    let items = entries.len();
    // Read before the listings below: the gate compares one listing's.
    let peak_working_set = peak_working_set();
    drop(entries);
    Ok(Report {
        items,
        enumerate,
        sort,
        peak_working_set,
        service: time_service(dir)?,
    })
}

/// Lists `dir` [`ROUNDS`] times through [`DirService`].
fn time_service(dir: &Path) -> io::Result<ServiceTimes> {
    let (events, received) = flume::unbounded();
    let service = DirService::new(
        Arc::new(RealFs),
        Arc::new(move |event| {
            let _ = events.send(event);
        }),
    );
    let options = ListOptions {
        sort: SortSpec::default(),
        show_hidden: false,
        watch: false,
        follow_shortcut: false,
    };
    // Enumerating, sorting, the whole of it, dropping the list.
    let mut took = [const { Vec::<Duration>::new() }; 4];
    let mut first_entries = Vec::new();
    let mut items = None;
    for _ in 0..ROUNDS {
        service.navigate(dir.to_path_buf(), options);
        let mut first = None;
        loop {
            match received
                .recv_timeout(Duration::from_secs(120))
                .map_err(io::Error::other)?
            {
                IoEvent::Listing {
                    complete,
                    entries,
                    timing,
                    ..
                } => {
                    if !entries.is_empty() {
                        first.get_or_insert(timing.total);
                    }
                    if !complete {
                        continue;
                    }
                    let count = entries.len();
                    if *items.get_or_insert(count) != count {
                        return Err(io::Error::other("the fixture changed between listings"));
                    }
                    first_entries.extend(first);
                    let started = Instant::now();
                    drop(entries);
                    let free = started.elapsed();
                    let round = [timing.enumerate, timing.sort, timing.total, free];
                    for (all, one) in took.iter_mut().zip(round) {
                        all.push(one);
                    }
                    break;
                }
                IoEvent::ListFailed { error, .. } => return Err(io::Error::other(error)),
                IoEvent::IsFile { .. }
                | IoEvent::InArchive { .. }
                | IoEvent::FolderShortcut { .. } => {
                    return Err(io::Error::other(
                        "the fixture is no longer a local directory",
                    ));
                }
                _ => {}
            }
        }
    }
    for samples in &mut took {
        samples.sort_unstable();
    }
    let [enumerate, sort, total, free] = took.each_ref().map(|all| all[all.len() / 2]);
    let totals = &took[2];
    let total_p95 = totals[(totals.len() * 95).div_ceil(100) - 1];
    first_entries.sort_unstable();
    Ok(ServiceTimes {
        items: items.unwrap_or_default(),
        enumerate,
        sort,
        total,
        total_p95,
        first_entries: first_entries.get(first_entries.len() / 2).copied(),
        free,
    })
}

/// Name of item `i`: mixed case, digits and a few shapes, so the name sort has real work to do.
fn item_name(i: usize) -> String {
    let n = i.wrapping_mul(2_654_435_761) % 1_000_000;
    match i % 4 {
        0 => format!("Report {n} final.txt"),
        1 => format!("img_{n:06}.JPG"),
        2 => format!("notes-{n}.md"),
        _ => format!("Data{n}"),
    }
}

/// Creates items until `dir` has `want`, one in [`FOLDER_EVERY`] a folder, the rest empty files.
fn fill(dir: &Path, want: usize) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let have = std::fs::read_dir(dir)?.count();
    if have >= want {
        return Ok(());
    }
    let missing = want - have;
    std::thread::scope(|scope| {
        let writers: Vec<_> = (0..WRITERS)
            .map(|w| {
                scope.spawn(move || -> io::Result<()> {
                    for i in (w..missing).step_by(WRITERS) {
                        // The count already there is part of the name, so a top-up never
                        // collides with what is in the folder.
                        let path: PathBuf = dir.join(format!("{}.{have}-{i}", item_name(i)));
                        if i % FOLDER_EVERY == 0 {
                            std::fs::create_dir(&path)?;
                        } else {
                            std::fs::File::create(&path)?;
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        writers.into_iter().try_for_each(|w| {
            w.join()
                .unwrap_or_else(|_| Err(io::Error::other("a file writer panicked")))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_mixed_and_distinct_enough() {
        let names: std::collections::HashSet<_> = (0..1000).map(item_name).collect();
        assert!(names.len() > 900);
        let has = |ext: &str| {
            names
                .iter()
                .any(|n| Path::new(n).extension().is_some_and(|e| e == ext))
        };
        assert!(has("JPG"));
        assert!(has("md"));
    }

    #[test]
    fn fill_tops_up_and_a_second_call_adds_nothing() {
        let fixture = tempfile::tempdir().expect("fixture");
        let dir = fixture.path();
        fill(dir, 25).expect("fill");
        assert_eq!(std::fs::read_dir(dir).expect("read").count(), 25);
        fill(dir, 25).expect("fill again");
        assert_eq!(std::fs::read_dir(dir).expect("read").count(), 25);
        let report = time_listing(dir).expect("listing");
        assert_eq!(report.items, 25);
        assert!(report.body().contains("items: 25\n"));
        assert!(report.body().contains("service_total_ms: "));
        assert_eq!(report.service.items, 25);
        assert!(report.service.first_entries.is_some());
        assert!(report.service.total_p95 >= report.service.total);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn measure_uses_an_existing_fixture_without_writing() {
        let fixture = tempfile::tempdir().expect("fixture");
        let dir = fixture.path();
        let file = dir.join("existing");
        std::fs::write(&file, b"sample").expect("write fixture file");
        assert_eq!(measure(Some(dir)).expect("listing").items, 1);
        assert_eq!(std::fs::read_dir(dir).expect("read fixture").count(), 1);
        assert_eq!(std::fs::read(file).expect("fixture content"), b"sample");
        let missing = dir.join("missing");
        assert_eq!(
            measure(Some(&missing)).expect_err("missing fixture").kind(),
            io::ErrorKind::NotFound
        );
        assert!(!missing.exists());
        assert_eq!(
            measure(None).expect_err("explicit fixture required").kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
