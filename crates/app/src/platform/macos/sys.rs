//! macOS system queries used by the shared workspace.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use arke_platform::macos::{self, Volume};
use parking_lot::RwLock;

pub(crate) use super::super::unported::sys::*;

/// A snapshot refreshed on the places worker. Calls from GPUI only read this snapshot.
static VOLUMES: RwLock<Option<Arc<[Volume]>>> = RwLock::new(None);

pub(super) fn refresh_volumes() -> Arc<[Volume]> {
    let volumes: Arc<[Volume]> = macos::mounted_volumes().into();
    *VOLUMES.write() = Some(Arc::clone(&volumes));
    volumes
}

fn volumes() -> Option<Arc<[Volume]>> {
    VOLUMES.read().clone()
}

fn volume_at<'a>(volumes: &'a [Volume], path: &Path) -> Option<&'a Volume> {
    volumes
        .iter()
        .filter(|volume| path.starts_with(&volume.path))
        .max_by_key(|volume| volume.path.as_os_str().len())
}

pub(crate) fn mount_points() -> Vec<PathBuf> {
    volumes().map_or_else(Vec::new, |all| all.iter().map(|v| v.path.clone()).collect())
}

pub(crate) fn mount_point_of(path: &Path) -> Option<PathBuf> {
    Some(volume_at(&volumes()?, path)?.path.clone())
}

fn network_volume(path: &Path) -> Option<bool> {
    Some(volume_at(&volumes()?, path)?.remote)
}

pub(crate) fn is_network_path(path: &Path) -> bool {
    network_volume(path).unwrap_or(false)
}

pub(super) fn on_local_volume(path: &Path) -> bool {
    network_volume(path) == Some(false)
}

pub(crate) fn network_drive_roots() -> Vec<PathBuf> {
    volumes().map_or_else(Vec::new, |all| {
        all.iter()
            .filter(|volume| volume.browsable && volume.remote)
            .map(|volume| volume.path.clone())
            .collect()
    })
}

/// POSIX time rounded down to whole seconds, including dates before the epoch.
pub(super) fn unix_seconds(time: SystemTime) -> Option<i64> {
    let secs = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(before) => {
            let duration = before.duration();
            let sec = i64::try_from(duration.as_secs()).ok()?.checked_neg()?;
            sec.checked_sub(i64::from(duration.subsec_nanos() != 0))?
        }
    };
    Some(secs)
}

pub(crate) fn clock() -> arke_core::index_query::Clock {
    let now = unix_seconds(SystemTime::now()).unwrap_or_default();
    arke_core::index_query::Clock { now, utc_offset: 0 }
}

pub(crate) fn refresh_ui_settings() {
    crate::theme::set_system_fonts(Some("Helvetica Neue"), Some("Menlo"));
}

pub(crate) fn sync_ui_settings(cx: &mut gpui::App) {
    refresh_ui_settings();
    cx.set_reduce_motion(!crate::motion::enabled());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_lookup_uses_the_most_specific_whole_path() {
        let volumes = [
            Volume {
                path: PathBuf::from("/"),
                remote: false,
                browsable: true,
                space: None,
            },
            Volume {
                path: PathBuf::from("/Volumes/Share"),
                remote: true,
                browsable: true,
                space: None,
            },
        ];
        assert_eq!(
            volume_at(&volumes, Path::new("/Volumes/Share/a")),
            Some(&volumes[1])
        );
        assert_eq!(
            volume_at(&volumes, Path::new("/Volumes/Share2/a")),
            Some(&volumes[0])
        );
        assert_eq!(volume_at(&volumes, Path::new("relative")), None);
    }
}
