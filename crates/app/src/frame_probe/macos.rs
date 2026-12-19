//! Opt-in snapshots of the main run loop, AppKit visibility and Metal frame source.

use std::io::{BufWriter, Write as _};
use std::sync::mpsc::{self, TrySendError};
use std::time::{Duration, Instant};

use gpui::App;
use serde_json::{Value, json};

const SAMPLE_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) fn start_macos_trace(cx: &App) {
    let Some(path) = std::env::var_os("ARKE_MAC_FRAME_TRACE") else {
        return;
    };
    let (send, receive) = mpsc::sync_channel::<Value>(8);
    crate::platform::spawn_thread("macos-frame-trace", move || {
        let result = (|| -> std::io::Result<()> {
            let mut out = BufWriter::new(std::fs::File::create_new(path)?);
            while let Ok(sample) = receive.recv() {
                serde_json::to_writer(&mut out, &sample)?;
                writeln!(out)?;
                out.flush()?;
            }
            Ok(())
        })();
        if let Err(err) = result {
            log::warn!("macOS frame trace could not be written: {err}");
        }
    });
    let origin = Instant::now();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(SAMPLE_INTERVAL).await;
            // Sample outside an individual Window::update and independently of frame delivery.
            let sample = cx.update(|cx| diagnostic_sample(origin, &cx.debug_state()));
            if matches!(send.try_send(sample), Err(TrySendError::Disconnected(_))) {
                break;
            }
        }
    })
    .detach();
}

fn diagnostic_sample(origin: Instant, state: &Value) -> Value {
    let windows: Vec<_> = state["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|window| {
            let platform = &window["platform"];
            json!({
                "id": window["id"],
                "active": window["active"],
                "visibility": window["visibility"],
                "frame": window["frame"],
                "appkit": {
                    "occlusion_state_visible": platform["occlusion_state_visible"],
                    "is_visible": platform["is_visible"],
                    "is_key_window": platform["is_key_window"],
                    "is_miniaturized": platform["is_miniaturized"],
                    "is_on_active_space": platform["is_on_active_space"],
                },
                "frame_source": platform["frame_source"],
                "renderer_attached": platform["renderer"]["display_link_attached"],
            })
        })
        .collect();
    json!({
        "time_ms": origin.elapsed().as_secs_f64() * 1_000.,
        "thermal": state["thermal_state"],
        "power": state["power_mode"],
        "application_active": state["platform"]["app_is_active"],
        "application_hidden": state["platform"]["app_is_hidden"],
        "windows": windows,
    })
}
