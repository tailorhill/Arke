//! Local filesystem operations for the macOS shell.

use std::ffi::{CStr, CString, OsStr};
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::error::PlatformError;
use crate::types::{FileOp, OpOutcome, OpProgress};

/// Whether the macOS filesystem layer can run the operation.
pub const fn supports(op: &FileOp) -> bool {
    matches!(
        op,
        FileOp::NewFolder { .. } | FileOp::NewFile { .. } | FileOp::Rename { .. }
    )
}

enum Action {
    CreateDirectory,
    CreateFile,
    Rename(CString),
}

/// Runs a local operation on a background thread.
pub fn run(op: &FileOp, progress: &OpProgress) -> Result<OpOutcome, PlatformError> {
    debug_assert!(!arke_core::fs::is_ui_thread());
    if progress.cancel.load(Ordering::Relaxed) {
        return Ok(OpOutcome::Cancelled);
    }

    let (parent, name, action) = match op {
        FileOp::NewFolder { parent, name } => (parent.as_path(), name, Action::CreateDirectory),
        FileOp::NewFile { parent, name } => (parent.as_path(), name, Action::CreateFile),
        FileOp::Rename { path, new_name } => {
            let parent = path.parent().ok_or_else(invalid_path)?;
            // Path::file_name ignores trailing separators and ".", which could otherwise change
            // the meaning of a pathname ending in a symlink.
            let raw_leaf = path
                .as_os_str()
                .as_bytes()
                .rsplit(|&byte| byte == b'/')
                .next();
            let source = path
                .file_name()
                .filter(|leaf| raw_leaf == Some(leaf.as_bytes()))
                .ok_or_else(invalid_path)?;
            (parent, new_name, Action::Rename(component(source)?))
        }
        _ => return Err(PlatformError::Unsupported),
    };
    let name = component(OsStr::new(name))?;
    let parent = local_parent(parent)?;
    progress.wait_if_paused();
    if progress.cancel.load(Ordering::Relaxed) {
        return Ok(OpOutcome::Cancelled);
    }
    match action {
        Action::CreateDirectory => make_directory(&parent, &name),
        Action::CreateFile => make_file(&parent, &name),
        Action::Rename(source) => rename_entry(&parent, &source, &name),
    }?;
    progress.done.fetch_add(1, Ordering::Relaxed);
    Ok(OpOutcome::Done)
}

fn invalid_path() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn component(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if matches!(bytes, b"" | b"." | b"..") || bytes.contains(&b'/') {
        return Err(invalid_path());
    }
    CString::new(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn local_parent(path: &Path) -> Result<File, PlatformError> {
    if !path.is_absolute() {
        return Err(invalid_path().into());
    }
    // Keep both names relative to the same open directory so the filesystem resolves that
    // directory once. Strip trailing separators and "." so O_NOFOLLOW applies to the actual
    // parent component. A symlink in its place must not redirect an operation.
    let path: PathBuf = path.components().collect();
    let parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: parent is an open directory and stat is aligned, writable statfs storage.
    let status = unsafe { libc::fstatfs(parent.as_raw_fd(), stat.as_mut_ptr()) };
    check_status(status)?;
    // SAFETY: fstatfs succeeded and initialized the supplied record.
    let stat = unsafe { stat.assume_init() };
    if stat.f_flags & libc::MNT_LOCAL.cast_unsigned() == 0 {
        return Err(PlatformError::Unsupported);
    }
    Ok(parent)
}

fn make_directory(parent: &File, name: &CStr) -> io::Result<()> {
    // SAFETY: parent is an open directory and name is a NUL-terminated single component.
    let status = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o777) };
    check_status(status)
}

fn make_file(parent: &File, name: &CStr) -> io::Result<()> {
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC;
    let mode: libc::c_int = 0o666;
    // SAFETY: parent is an open directory, name is a NUL-terminated single component, and the
    // creation mode is passed as the C-promoted int required by the variadic openat.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor owned by this scope.
    let _file = unsafe { OwnedFd::from_raw_fd(fd) };
    Ok(())
}

fn rename_entry(parent: &File, source: &CStr, target: &CStr) -> io::Result<()> {
    let fd = parent.as_raw_fd();
    // SAFETY: fd is an open directory, and both names are NUL-terminated single components
    // that remain alive throughout the call. RENAME_EXCL makes the no-clobber check atomic.
    let status =
        unsafe { libc::renameatx_np(fd, source.as_ptr(), fd, target.as_ptr(), libc::RENAME_EXCL) };
    check_status(status)
}

fn check_status(status: libc::c_int) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn make_folder(parent: &Path, name: &str) -> FileOp {
        FileOp::NewFolder {
            parent: parent.to_owned(),
            name: name.into(),
        }
    }

    fn rename(path: &Path, new_name: &str) -> FileOp {
        FileOp::Rename {
            path: path.to_owned(),
            new_name: new_name.into(),
        }
    }

    fn execute(op: &FileOp) -> Result<OpOutcome, PlatformError> {
        run(op, &OpProgress::default())
    }

    fn io_kind(result: Result<OpOutcome, PlatformError>, kind: io::ErrorKind) {
        assert!(
            matches!(result, Err(PlatformError::Io(ref error)) if error.kind() == kind),
            "{result:?}"
        );
    }

    #[test]
    fn creates_empty_items_without_replacing_existing_data() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let directory = make_folder(root, "測試");
        let file = FileOp::NewFile {
            parent: root.to_owned(),
            name: "notes.txt".into(),
        };
        assert!(supports(&directory) && supports(&file));
        assert_eq!(execute(&directory).unwrap(), OpOutcome::Done);
        assert_eq!(execute(&file).unwrap(), OpOutcome::Done);
        assert!(root.join("測試").is_dir());
        let notes = root.join("notes.txt");
        assert_eq!(fs::read(&notes).unwrap(), b"");
        fs::write(&notes, b"preserve").unwrap();
        io_kind(execute(&directory), io::ErrorKind::AlreadyExists);
        io_kind(execute(&file), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&notes).unwrap(), b"preserve");
    }

    #[test]
    fn rename_refuses_taken_names_and_moves_symlinks_as_leaves() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let target = root.join("target.txt");
        let link = root.join("link");
        let occupied = root.join("occupied");
        fs::write(&target, b"target").unwrap();
        symlink("target.txt", &link).unwrap();
        symlink("missing.txt", &occupied).unwrap();
        io_kind(
            execute(&rename(&link, "occupied")),
            io::ErrorKind::AlreadyExists,
        );
        assert_eq!(fs::read_link(&occupied).unwrap(), Path::new("missing.txt"));
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("target.txt"));
        assert_eq!(execute(&rename(&link, "moved")).unwrap(), OpOutcome::Done);
        assert!(!link.exists());
        assert_eq!(
            fs::read_link(root.join("moved")).unwrap(),
            Path::new("target.txt")
        );
        assert_eq!(fs::read(&target).unwrap(), b"target");
    }

    #[test]
    fn rename_uses_the_volume_case_and_unicode_rules() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let source = root.join("Mixed");
        fs::write(&source, b"case").unwrap();
        assert_eq!(execute(&rename(&source, "mixed")).unwrap(), OpOutcome::Done);
        let appearance = fs::read_dir(root)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name();
        assert_eq!(appearance, "mixed");
        let decomposed = root.join("e\u{301}.txt");
        fs::write(&decomposed, b"unicode").unwrap();
        assert_eq!(
            execute(&rename(&decomposed, "é.txt")).unwrap(),
            OpOutcome::Done
        );
        assert_eq!(fs::read(root.join("é.txt")).unwrap(), b"unicode");
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    }

    #[test]
    fn concurrent_renames_cannot_replace_the_winner() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(root.join("first"), b"first").unwrap();
        fs::write(root.join("second"), b"second").unwrap();
        let first = rename(&root.join("first"), "common");
        let second = rename(&root.join("second"), "common");
        let start = std::sync::Barrier::new(2);
        let (one, two) = std::thread::scope(|scope| {
            let one = scope.spawn(|| {
                start.wait();
                execute(&first)
            });
            start.wait();
            let two = execute(&second);
            (one.join().unwrap(), two)
        });
        let won = if one.is_ok() {
            io_kind(two, io::ErrorKind::AlreadyExists);
            "first"
        } else {
            io_kind(one, io::ErrorKind::AlreadyExists);
            assert_eq!(two.unwrap(), OpOutcome::Done);
            "second"
        };
        assert_eq!(fs::read(root.join("common")).unwrap(), won.as_bytes());
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    }

    #[test]
    fn invalid_names_and_cancelled_operations_leave_the_fixture_unchanged() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        for name in ["", ".", "..", "nested/folder", "folder/", "nul\0name"] {
            io_kind(
                execute(&make_folder(root, name)),
                io::ErrorKind::InvalidInput,
            );
        }
        io_kind(
            execute(&make_folder(Path::new("relative"), "folder")),
            io::ErrorKind::InvalidInput,
        );
        let progress = OpProgress::default();
        progress.request_cancel();
        assert_eq!(
            run(&make_folder(root, "cancelled"), &progress).unwrap(),
            OpOutcome::Cancelled
        );
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    }

    #[test]
    fn missing_and_inaccessible_paths_fail_without_creating_anything() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        io_kind(
            execute(&rename(&root.join("gone"), "new")),
            io::ErrorKind::NotFound,
        );
        io_kind(
            execute(&make_folder(&root.join("gone"), "new")),
            io::ErrorKind::NotFound,
        );
        let restricted = root.join("restricted");
        fs::create_dir(&restricted).unwrap();
        fs::set_permissions(&restricted, fs::Permissions::from_mode(0o500)).unwrap();
        let result = execute(&make_folder(&restricted, "new"));
        fs::set_permissions(&restricted, fs::Permissions::from_mode(0o700)).unwrap();
        io_kind(result, io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_dir(restricted).unwrap().count(), 0);
    }

    #[test]
    fn a_symlink_in_place_of_the_parent_cannot_redirect_a_creation() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        symlink("target", root.join("redirect")).unwrap();
        for parent in ["redirect", "redirect/", "redirect/."] {
            assert!(execute(&make_folder(&root.join(parent), "new")).is_err());
        }
        assert_eq!(fs::read_dir(target).unwrap().count(), 0);
    }

    #[test]
    fn a_rename_requires_an_unambiguous_final_component() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::create_dir(root.join("target")).unwrap();
        symlink("target", root.join("redirect")).unwrap();
        for source in ["redirect/", "redirect/.", "redirect/.."] {
            io_kind(
                execute(&rename(&root.join(source), "new")),
                io::ErrorKind::InvalidInput,
            );
        }
        assert_eq!(
            fs::read_link(root.join("redirect")).unwrap(),
            Path::new("target")
        );
        assert!(root.join("target").is_dir());
        assert!(!root.join("new").exists());
    }

    #[test]
    fn unsupported_batch_rename_leaves_all_sources_in_place() {
        let fixture = tempfile::tempdir().unwrap();
        let source = fixture.path().join("first");
        fs::write(&source, b"preserve").unwrap();
        let batch = FileOp::RenameMany {
            items: vec![(source.clone(), "second".into())],
        };
        assert!(!supports(&batch));
        assert!(matches!(execute(&batch), Err(PlatformError::Unsupported)));
        assert_eq!(fs::read(source).unwrap(), b"preserve");
    }
}
