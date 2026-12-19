//! The macOS services used by the local browser.

use std::io;
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::types::FileDetails;

pub mod file_ops;

/// A mounted volume from the system's cached mount table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// The absolute mount point, in its original path encoding.
    pub path: PathBuf,
    /// The filesystem is not marked local by the kernel.
    pub remote: bool,
    /// The system root or a user-visible volume mounted under `/Volumes`.
    pub browsable: bool,
    /// Cached available and total bytes, omitted for remote volumes or unknown sizes.
    pub space: Option<(u64, u64)>,
}

/// Mounted volumes without querying the mounts themselves. Read on a background thread.
pub fn mounted_volumes() -> Vec<Volume> {
    debug_assert!(!arke_core::fs::is_ui_thread());
    let stats = match mount_table() {
        Ok(stats) => stats,
        Err(err) => {
            log::warn!("could not read the macOS mount table: {err}");
            return Vec::new();
        }
    };
    let mut volumes: Vec<_> = stats.iter().filter_map(mounted_volume).collect();
    volumes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    volumes
}

fn mount_table() -> io::Result<Vec<libc::statfs>> {
    // SAFETY: a null buffer with size zero asks only for the count. MNT_NOWAIT requests cached data.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    let capacity = usize::try_from(count)
        .map_err(|_negative_count| io::Error::last_os_error())?
        .saturating_add(8);
    let bytes = capacity
        .checked_mul(size_of::<libc::statfs>())
        .and_then(|bytes| libc::c_int::try_from(bytes).ok())
        .ok_or_else(|| io::Error::other("macOS mount table is too large"))?;
    let mut stats = Vec::<libc::statfs>::new();
    stats
        .try_reserve_exact(capacity)
        .map_err(io::Error::other)?;
    // SAFETY: the vector has storage for at least `capacity` aligned records, and `bytes` is
    // exactly that storage size. The pointer remains valid during the call.
    let written = unsafe { libc::getfsstat(stats.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    let written = usize::try_from(written).map_err(|_negative_count| io::Error::last_os_error())?;
    if written >= capacity {
        return Err(io::Error::other(
            "macOS mount table grew during enumeration",
        ));
    }
    // SAFETY: the successful call initialized `written` complete records within the allocation.
    unsafe { stats.set_len(written) };
    Ok(stats)
}

fn mounted_volume(stat: &libc::statfs) -> Option<Volume> {
    let end = stat.f_mntonname.iter().position(|&byte| byte == 0)?;
    let bytes: Vec<_> = stat.f_mntonname[..end]
        .iter()
        .map(|&byte| byte.to_ne_bytes()[0])
        .collect();
    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
    if !path.is_absolute() {
        return None;
    }
    let browse = stat.f_flags & libc::MNT_DONTBROWSE.cast_unsigned() == 0;
    let browsable =
        path == Path::new("/") || (browse && path.parent() == Some(Path::new("/Volumes")));
    let remote = stat.f_flags & libc::MNT_LOCAL.cast_unsigned() == 0;
    let space = (!remote
        && !matches!(stat.f_bsize, 0 | u32::MAX)
        && stat.f_bavail <= stat.f_blocks
        && stat.f_blocks != u64::MAX)
        .then(|| {
            let block = u64::from(stat.f_bsize);
            (
                stat.f_bavail.saturating_mul(block),
                stat.f_blocks.saturating_mul(block),
            )
        });
    Some(Volume {
        path,
        remote,
        browsable,
        space,
    })
}

/// Access time and allocated bytes for an item itself. Read on a background thread.
pub fn file_details(path: &Path) -> FileDetails {
    debug_assert!(!arke_core::fs::is_ui_thread());
    std::fs::symlink_metadata(path).map_or_else(
        |_| FileDetails::default(),
        |metadata| FileDetails {
            accessed: metadata.accessed().ok(),
            // Darwin's st_blocks counts 512-byte units, independent of st_blksize.
            size_on_disk: metadata.blocks().checked_mul(512),
        },
    )
}

/// Expands the user's home in the address bar. An unrepresentable home keeps the typed input.
pub fn expand_env(input: &str) -> String {
    let Some(rest) = input.strip_prefix('~') else {
        return input.to_owned();
    };
    let home = crate::paths::home();
    match (home.to_str(), rest) {
        (Some(home), "") => home.to_owned(),
        (Some(home), rest) if rest.starts_with('/') => {
            format!("{}{rest}", home.trim_end_matches('/'))
        }
        _ => input.to_owned(),
    }
}

/// Highest resident size of the current process since launch, in bytes on Darwin.
pub fn peak_resident_bytes() -> Option<u64> {
    u64::try_from(rusage()?.ru_maxrss).ok()
}

/// Resource usage of the current process since launch.
pub struct ProcessUsage {
    /// Highest resident size, in bytes on Darwin.
    pub peak_resident_bytes: u64,
    /// Total user and system CPU time for all threads in the process.
    pub cpu_time: Duration,
}

/// Reports lifetime resource usage. Sample on a background thread after a benchmark.
pub fn process_usage() -> Option<ProcessUsage> {
    let usage = rusage()?;
    Some(ProcessUsage {
        peak_resident_bytes: u64::try_from(usage.ru_maxrss).ok()?,
        cpu_time: timeval_duration(usage.ru_utime)?
            .checked_add(timeval_duration(usage.ru_stime)?)?,
    })
}

fn rusage() -> Option<libc::rusage> {
    let mut usage = MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: `usage` points to writable rusage storage of the size and alignment required.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: getrusage returned success and initialized the supplied rusage.
    Some(unsafe { usage.assume_init() })
}

fn timeval_duration(time: libc::timeval) -> Option<Duration> {
    duration_from_time_parts(
        u64::try_from(time.tv_sec).ok()?,
        u64::try_from(time.tv_usec).ok()?,
    )
}

fn duration_from_time_parts(seconds: u64, micros: u64) -> Option<Duration> {
    if micros >= 1_000_000 {
        return None;
    }
    Duration::from_secs(seconds).checked_add(Duration::from_micros(micros))
}

/// Reports the kernel's wall-clock process start timestamp since the Unix epoch.
pub fn process_start_unix() -> Option<Duration> {
    let pid = libc::pid_t::try_from(std::process::id()).ok()?;
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: PROC_PIDTBSDINFO expects an aligned proc_bsdinfo buffer of this exact size.
    // The local storage remains writable for the entire call, and only this process is queried.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: a full-size result initialized the proc_bsdinfo record.
    let info = unsafe { info.assume_init() };
    duration_from_time_parts(info.pbi_start_tvsec, info.pbi_start_tvusec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(path: &[u8], flags: libc::c_int) -> Volume {
        // SAFETY: statfs contains only integer fields, for which zero is a valid value.
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        stat.f_flags = flags.cast_unsigned();
        stat.f_bsize = 4096;
        stat.f_blocks = 64;
        stat.f_bavail = 32;
        for (byte, &from) in stat.f_mntonname.iter_mut().zip(path) {
            *byte = libc::c_char::from_ne_bytes([from]);
        }
        mounted_volume(&stat).unwrap()
    }

    #[test]
    fn mount_snapshot_keeps_original_names_and_marks_visible_volumes() {
        use std::os::unix::ffi::OsStrExt as _;

        let root = volume(b"/", libc::MNT_LOCAL | libc::MNT_DONTBROWSE);
        assert!(root.browsable);
        assert_eq!(root.space, Some((32 * 4096, 64 * 4096)));
        let external = volume(b"/Volumes/disk-\xff", libc::MNT_LOCAL);
        assert_eq!(external.path.as_os_str().as_bytes(), b"/Volumes/disk-\xff");
        assert!(external.browsable);
        assert!(!volume(b"/System/Volumes/Data", libc::MNT_LOCAL).browsable);
        assert!(!volume(b"/Volumes/hidden", libc::MNT_DONTBROWSE).browsable);
        let remote = volume(b"/Volumes/remote", 0);
        assert!(remote.remote && remote.browsable);
        assert_eq!(remote.space, None);
    }

    #[test]
    fn reports_current_process_start_and_usage() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let process_start = process_start_unix().unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        assert!(process_start > Duration::ZERO);
        assert!(process_start <= now);
        assert_eq!(process_start_unix(), Some(process_start));

        let usage = process_usage().unwrap();
        assert!(usage.peak_resident_bytes > 0);
        let later_peak = peak_resident_bytes().unwrap();
        assert!(later_peak >= usage.peak_resident_bytes);
        assert!(process_usage().unwrap().cpu_time >= usage.cpu_time);
    }
}
