//! Window benchmark lifecycle under simulated GPUI visibility changes.

use super::*;
use crate::bench::{Bench, BenchMode};

#[gpui::test]
fn occluded_grid_benchmark_writes_error_and_closes_window(cx: &mut TestAppContext) {
    let fixture = tempfile::tempdir().unwrap();
    let report = fixture.path().join("report.txt");
    let folder = "/benchmark";
    let fs = FakeFs::new();
    fs.insert_many(folder, 1_000);
    let services = Services {
        fs,
        shell: Arc::new(FakeShell::default()),
        remotes: crate::remote_shell::test_remotes(),
    };
    let bench = Bench::new(BenchMode::ScrollGrid, Some(report.clone()));
    let (workspace, cx) =
        setup_workspace_services_with_bench(cx, services, folder.into(), Some(bench));
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "the fixture listing is ready", loaded(folder));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(view.update(cx, |view, _| view.metrics.first_listing.is_some()));
    assert!(cx.update(|window, _| window.is_visible()));

    cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    cx.run_until_parked();

    assert!(cx.windows().is_empty(), "the benchmark window closed");
    assert_eq!(
        std::fs::read_to_string(report).unwrap().trim(),
        "error: benchmark window became occluded"
    );
}
