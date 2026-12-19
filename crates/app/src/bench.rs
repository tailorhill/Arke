//! Window benchmark modes (`--bench startup|scroll|scroll-grid`). The headless search index
//! benchmark (`--bench index`) is in `bench_index.rs`.
//!
//! - startup: time from cold start to first frame and to the first fully listed directory, then
//!   exit.
//! - scroll: after the listing loads, scroll `SCROLL_STEP` rows per frame, recording frame
//!   intervals and row build time. Every frame rebuilds the visible rows, the worst case for a
//!   virtualized list. macOS stops at 300 intervals or the end of the listing.
//!
//! Results go to the `--bench-out` file (release builds have no console).

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use gpui::{App, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BenchMode {
    Startup,
    Scroll,
    /// Scroll the large-icon grid while thumbnails load in the background.
    ScrollGrid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    WaitingListing,
    Scrolling,
    Done,
}

pub(crate) const SCROLL_STEP: usize = if cfg!(target_os = "macos") { 30 } else { 40 };
/// A grid row is about 124px. Two rows per frame is roughly a hard wheel flick and lets thumbnails
/// load mid-scroll.
pub(crate) const GRID_SCROLL_STEP: usize = 2;
const MACOS_SCROLL_FRAME_LIMIT: usize = 300;

pub(crate) struct Bench {
    mode: BenchMode,
    out: Option<PathBuf>,
    phase: Phase,
    last_frame: Option<Instant>,
    /// First rendering callback with visible entries, including a partial listing.
    first_entries_frame: Option<Instant>,
    /// Frame intervals (ms) while loading; shows the UI keeps rendering during listing.
    loading_frames: Vec<f64>,
    scroll_frames: Vec<f64>,
    rows_time: Vec<f64>,
    pub(crate) scroll_ix: usize,
}

pub(crate) enum BenchStep {
    Continue,
    ScrollTo(usize),
    Finish,
}

/// Gives the macOS runner the PID of the process that LaunchServices started.
#[cfg(target_os = "macos")]
pub(crate) fn publish_pid() {
    use std::io::Write as _;

    let Some(path) = std::env::var_os("ARKE_BENCH_PID_FILE") else {
        return;
    };
    if let Err(err) = std::fs::File::create_new(path)
        .and_then(|mut file| writeln!(file, "{}", std::process::id()))
    {
        log::warn!("cannot publish benchmark PID: {err}");
    }
}

impl Bench {
    pub(crate) const fn new(mode: BenchMode, out: Option<PathBuf>) -> Self {
        Self {
            mode,
            out,
            phase: Phase::WaitingListing,
            last_frame: None,
            first_entries_frame: None,
            loading_frames: Vec::new(),
            scroll_frames: Vec::new(),
            rows_time: Vec::new(),
            scroll_ix: 0,
        }
    }

    pub(crate) const fn mode(&self) -> BenchMode {
        self.mode
    }

    #[cfg(target_os = "macos")]
    pub(crate) const fn has_drawn(&self) -> bool {
        self.last_frame.is_some()
    }

    pub(crate) fn record_rows(&mut self, elapsed: Duration) {
        if self.phase == Phase::Scrolling {
            self.rows_time.push(elapsed.as_secs_f64() * 1e3);
        }
    }

    /// Called once per frame.
    pub(crate) fn on_frame(&mut self, listing_ready: bool, entry_count: usize) -> BenchStep {
        let now = Instant::now();
        if entry_count != 0 {
            self.first_entries_frame.get_or_insert(now);
        }
        if let Some(last) = self.last_frame.replace(now) {
            let ms = (now - last).as_secs_f64() * 1e3;
            match self.phase {
                Phase::WaitingListing => self.loading_frames.push(ms),
                Phase::Scrolling => self.scroll_frames.push(ms),
                Phase::Done => {}
            }
        }
        match self.phase {
            Phase::WaitingListing if listing_ready => {
                if self.mode == BenchMode::Startup || entry_count == 0 {
                    self.phase = Phase::Done;
                    BenchStep::Finish
                } else {
                    self.phase = Phase::Scrolling;
                    self.scroll_ix = 0;
                    BenchStep::ScrollTo(0)
                }
            }
            Phase::Scrolling => {
                self.scroll_ix += self.scroll_step();
                if self.scroll_ix >= entry_count
                    || (cfg!(target_os = "macos")
                        && self.scroll_frames.len() >= MACOS_SCROLL_FRAME_LIMIT)
                {
                    self.phase = Phase::Done;
                    BenchStep::Finish
                } else {
                    BenchStep::ScrollTo(self.scroll_ix)
                }
            }
            _ => BenchStep::Continue,
        }
    }

    const fn scroll_step(&self) -> usize {
        if matches!(self.mode, BenchMode::ScrollGrid) {
            GRID_SCROLL_STEP
        } else {
            SCROLL_STEP
        }
    }

    fn report(&self, header: &str) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "{header}");
        let _ = writeln!(s, "mode: {:?}", self.mode);
        let first_entries_unix_ms = self.first_entries_frame.map_or(-1.0, |first| {
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            now.saturating_sub(first.elapsed()).as_secs_f64() * 1e3
        });
        let _ = writeln!(s, "first_entries_frame_unix_ms: {first_entries_unix_ms:.1}");
        let _ = writeln!(s, "loading_frames: {}", stats(&self.loading_frames));
        if self.mode != BenchMode::Startup {
            if cfg!(target_os = "macos") {
                let _ = writeln!(s, "scroll_frame_limit: {MACOS_SCROLL_FRAME_LIMIT}");
                let _ = writeln!(s, "scroll_rows_per_step: {}", self.scroll_step());
            }
            let _ = writeln!(s, "scroll_frames: {}", stats(&self.scroll_frames));
            let over = self.scroll_frames.iter().filter(|&&f| f > 33.4).count();
            let _ = writeln!(s, "scroll_frames_over_33ms: {over}");
            let _ = writeln!(s, "rows_build_ms: {}", stats(&self.rows_time));
        }
        #[cfg(target_os = "macos")]
        {
            use arke_platform::macos::{process_start_unix, process_usage};

            if let Some(start) = process_start_unix() {
                let _ = writeln!(s, "process_start_unix_ms: {:.3}", start.as_secs_f64() * 1e3);
            }
            if let Some(usage) = process_usage() {
                let _ = writeln!(s, "peak_working_set_bytes: {}", usage.peak_resident_bytes);
                let _ = writeln!(
                    s,
                    "process_cpu_ms: {:.3}",
                    usage.cpu_time.as_secs_f64() * 1e3
                );
            }
        }
        s
    }

    /// Writes the report off the main thread and keeps the window alive until it is finished.
    pub(crate) fn finish(self, result: Result<String, &'static str>, window: &Window, cx: &App) {
        let report = cx.background_executor().spawn(async move {
            let report = match result {
                Ok(header) => {
                    let report = self.report(&header);
                    log::info!("bench results:\n{report}");
                    report
                }
                Err(error) => {
                    log::warn!("benchmark interrupted: {error}");
                    format!("error: {error}\n")
                }
            };
            if let Some(out) = &self.out
                && let Err(err) = crate::bench_list::append(out, &format!("{report}\n"))
            {
                log::error!("cannot write {}: {err}", out.display());
            }
        });
        window
            .spawn(cx, async move |cx| {
                report.await;
                // Standalone benchmarks exit when their last window closes.
                let _ = cx.update(|window, _| window.remove_window());
            })
            .detach();
    }
}

fn stats(samples: &[f64]) -> String {
    if samples.is_empty() {
        return "n=0".into();
    }
    let mut v = samples.to_vec();
    v.sort_by(f64::total_cmp);
    let pct = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    let avg = v.iter().sum::<f64>() / v.len() as f64;
    format!(
        "n={} avg={avg:.2} p50={:.2} p95={:.2} p99={:.2} max={:.2}",
        v.len(),
        pct(0.5),
        pct(0.95),
        pct(0.99),
        v[v.len() - 1]
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn mac_scroll_modes_record_the_same_number_of_frames() {
        for (mode, rows) in [(BenchMode::Scroll, 10_000), (BenchMode::ScrollGrid, 1_000)] {
            let mut bench = Bench::new(mode, None);
            assert!(matches!(bench.on_frame(true, rows), BenchStep::ScrollTo(0)));
            for frame in 1..MACOS_SCROLL_FRAME_LIMIT {
                assert!(matches!(
                    bench.on_frame(true, rows),
                    BenchStep::ScrollTo(row) if row == frame * bench.scroll_step()
                ));
            }
            assert!(matches!(bench.on_frame(true, rows), BenchStep::Finish));
            assert_eq!(bench.scroll_frames.len(), MACOS_SCROLL_FRAME_LIMIT);
        }
    }
}
