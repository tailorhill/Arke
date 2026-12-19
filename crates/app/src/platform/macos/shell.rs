//! Local places, metadata and file operations for the macOS browser.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use arke_platform::macos;
use rust_i18n::t;

use super::sys::{on_local_volume, refresh_volumes, unix_seconds};
use crate::shell::{
    ClipboardFiles, FileDetails, FileOp, KnownFolder, OpOutcome, OpProgress, Place, PlaceKind,
    RecycledItem, SettledOp, Shell, ShellError, ShellMenu, Undo, WindowRef,
};

/// The macOS shell's local browsing and file naming operations.
#[derive(Default)]
pub(crate) struct SystemShell;

fn folder_places(home: &Path) -> Vec<Place> {
    if !home.is_absolute() || home == Path::new("/") {
        return Vec::new();
    }
    let label = home.file_name().map_or_else(
        || t!("place.profile").into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mut places = vec![Place {
        label,
        path: home.to_path_buf(),
        kind: PlaceKind::Folder(KnownFolder::Profile),
    }];
    // Leave checking these to navigation. Probing protected folders here can request access
    // before the user decides to visit them.
    places.extend(
        [
            ("Desktop", "place.desktop", KnownFolder::Desktop),
            ("Downloads", "place.downloads", KnownFolder::Downloads),
            ("Documents", "place.documents", KnownFolder::Documents),
            ("Pictures", "place.pictures", KnownFolder::Pictures),
            ("Music", "place.music", KnownFolder::Music),
            ("Movies", "place.videos", KnownFolder::Videos),
        ]
        .map(|(folder, label, kind)| Place {
            label: t!(label).into_owned(),
            path: home.join(folder),
            kind: PlaceKind::Folder(kind),
        }),
    );
    places
}

impl Shell for SystemShell {
    fn file_details(&self, path: &Path) -> FileDetails {
        macos::file_details(path)
    }

    fn load_places(&self) -> Vec<Place> {
        debug_assert!(
            !arke_core::fs::is_ui_thread(),
            "places are loaded on a worker"
        );
        let volumes = refresh_volumes();
        let mut places = folder_places(&arke_platform::paths::home());
        places.extend(
            volumes
                .iter()
                .filter(|volume| volume.browsable)
                .map(|volume| Place {
                    label: volume.path.file_name().map_or_else(
                        || t!("drive.root").into_owned(),
                        |name| name.to_string_lossy().into_owned(),
                    ),
                    path: volume.path.clone(),
                    kind: PlaceKind::Drive {
                        remote: volume.remote,
                        space: volume.space,
                    },
                }),
        );
        places
    }

    fn disk_spaces(&self, roots: &[PathBuf]) -> Vec<(PathBuf, (u64, u64))> {
        let volumes = refresh_volumes();
        volumes
            .iter()
            .filter(|volume| roots.contains(&volume.path))
            .filter_map(|volume| Some((volume.path.clone(), volume.space?)))
            .collect()
    }

    fn open(&self, _path: &Path, _sort: Option<arke_core::SortSpec>) -> Result<(), ShellError> {
        Err(unavailable())
    }

    fn expand_env(&self, input: &str) -> String {
        macos::expand_env(input)
    }

    fn format_time(&self, time: SystemTime) -> String {
        // Date cells render on the UI thread. UTC keeps formatting free of system time-zone IO.
        unix_seconds(time).map_or_default(|seconds| {
            let (year, month, day) = arke_core::time::civil_from_days(seconds.div_euclid(86_400));
            let of_day = seconds.rem_euclid(86_400);
            format!(
                "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
                of_day / 3600,
                of_day % 3600 / 60
            )
        })
    }

    fn file_op(&self, op: &FileOp, _owner: Option<WindowRef>) -> Result<OpOutcome, ShellError> {
        run_file_op(op, &OpProgress::default())
    }

    fn file_op_tracked(
        &self,
        op: &FileOp,
        _owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> (Result<OpOutcome, ShellError>, Option<Undo>) {
        (run_file_op(op, progress), None)
    }

    fn file_op_settled(
        &self,
        op: &SettledOp,
        owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> (Result<OpOutcome, ShellError>, Option<Undo>) {
        self.file_op_tracked(&op.op, owner, progress)
    }

    fn refuses(&self, op: &FileOp) -> Option<ShellError> {
        (!self.supports_file_op(op)).then(ShellError::file_operation_unavailable)
    }

    fn can_modify_files(&self) -> bool {
        false
    }

    fn can_rename(&self) -> bool {
        true
    }

    fn supports_file_op(&self, op: &FileOp) -> bool {
        macos::file_ops::supports(op)
    }

    fn set_clipboard_files(&self, _files: &ClipboardFiles) -> Result<u32, ShellError> {
        Err(unavailable())
    }

    fn clipboard_files(&self) -> Result<Option<(ClipboardFiles, u32)>, ShellError> {
        Ok(None)
    }

    fn clear_clipboard_if(&self, _seq: u32) {}

    fn clipboard_seq(&self) -> u32 {
        0
    }

    fn clipboard_has_files(&self) -> bool {
        false
    }

    fn is_local_disk(&self, path: &Path) -> bool {
        on_local_volume(path)
    }

    fn is_fixed_disk(&self, _path: &Path) -> bool {
        false
    }

    fn has_recycle_bin(&self, _path: &Path) -> bool {
        false
    }

    fn recycle_bin(
        &self,
        _found: &mut dyn FnMut(Vec<RecycledItem>) -> bool,
    ) -> Result<(), ShellError> {
        Err(ShellError::Unsupported)
    }

    fn file_icon(&self, _path: &Path, _size: u32) -> Option<arke_core::thumbs::Thumbnail> {
        None
    }

    fn has_shell_menu(&self, _items: &[(PathBuf, bool)], _background: bool) -> bool {
        false
    }

    fn shell_menu(
        &self,
        _paths: &[PathBuf],
        _background: bool,
        _extended: bool,
    ) -> Result<ShellMenu, ShellError> {
        Err(unavailable())
    }

    fn invoke_shell_menu(
        &self,
        _session: u64,
        _id: u32,
        _client_point: (i32, i32),
        _owner: Option<WindowRef>,
    ) -> Result<(), ShellError> {
        Err(unavailable())
    }

    fn release_shell_menu(&self, _session: u64) {}

    fn set_clipboard_text(&self, _text: &str) -> Result<(), ShellError> {
        Err(unavailable())
    }

    fn reveal_in_explorer(&self, _path: &Path, _select: bool) -> Result<(), ShellError> {
        Err(unavailable())
    }

    fn decode_ansi(&self, bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn run_file_op(op: &FileOp, progress: &OpProgress) -> Result<OpOutcome, ShellError> {
    debug_assert!(
        !arke_core::fs::is_ui_thread(),
        "file operations must not run on the UI thread"
    );
    macos::file_ops::run(op, progress).map_err(|error| match error {
        arke_platform::error::PlatformError::Unsupported => {
            ShellError::file_operation_unavailable()
        }
        other => other.into(),
    })
}

fn unavailable() -> ShellError {
    std::io::Error::from(std::io::ErrorKind::Unsupported).into()
}
