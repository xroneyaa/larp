//! Low-overhead, app-owned Windows support logging.
//!
//! Call [`start`] once, first in `main`, before Agility selection, logging or
//! worker threads. Windows' documented `SetStdHandle` redirects subsequent
//! stdout/stderr writes straight to one UTF-8 text file: no forwarding thread,
//! per-line timestamp beyond existing tracing output, extra logger, debug layer or counting allocator.
//!
//! Rust writes UTF-8; native code can retain old handles, use a CRT stream or
//! write arbitrary bytes, and is not guaranteed to be captured as UTF-8.
//! Aborts, `process::exit`, native termination and crashes bypass [`Session`]'s
//! destructor, so neither a completion line nor buffered final output is
//! guaranteed. This is support evidence, not a crash-proof logging service.

#![cfg(all(windows, feature = "support-log"))]

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};

const PREFIX: &str = "larp-support-";
const MAX_FILES: usize = 3;
const MAX_COLLISION: u16 = 9_999;
// Documented Windows file attributes/share mode. Keeping these constants local
// avoids enabling an otherwise unused Windows API module.
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Restores the borrowed original handles without closing them or changing their
/// rights, inheritance flags, or the process's stdin handle. Once installed, the
/// log handle deliberately remains valid until process exit: native/detached
/// writers may have cached it before restoration. Windows closes it on exit.
#[must_use = "dropping the session immediately restores stdout/stderr"]
pub struct Session {
    file: Option<File>,
    path: PathBuf,
    redirect: Redirect,
}

impl Session {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Starts support logging, or reports a best-effort diagnostic and continues
/// with the existing standard handles. There are no environment overrides.
///
/// The caller must retain the returned guard until its normal result/error line
/// has been printed. Output is redirected, not duplicated to the console.
pub fn start() -> Option<Session> {
    match try_start() {
        Ok(session) => Some(session),
        Err(error) => {
            // Avoid a second startup failure if an inherited stderr is absent.
            let _ = writeln!(io::stderr(), "Support log disabled: {error}");
            None
        }
    }
}

fn try_start() -> io::Result<Session> {
    let directory = package_root(&std::env::current_exe()?)?.join("logs");
    validate_directory(&directory)?;
    // Pin existing ancestors without delete sharing, then the new leaf as well.
    // Retention paths cannot be redirected by renaming an ancestor mid-cleanup.
    let mut directory_pins = pin_directories(&directory)?;
    outside_repo(&directory)?;
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if directory_pins
        .last()
        .is_none_or(|(path, _)| path != &directory)
    {
        directory_pins.push((directory.clone(), pin_directory(&directory)?));
    }
    validate_directory(&directory)?;

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let (path, file) = create_unique(
        &directory,
        stamp.as_secs(),
        stamp.subsec_nanos(),
        std::process::id(),
        |path| {
            outside_repo(path)?;
            OpenOptions::new()
                // FILE_APPEND_DATA, not FILE_WRITE_DATA: simultaneous stdout
                // and stderr writes cannot race a shared file cursor.
                .append(true)
                .create_new(true)
                // Do not change inherited handles. The new file is readable by
                // support tools, but cannot be deleted by another active run.
                .share_mode(FILE_SHARE_READ)
                .open(path)
        },
    )?;

    let redirect = Redirect::original()?;
    let mut session = Session {
        file: Some(file),
        path,
        redirect,
    };
    // Announce on the original console/pipe before redirecting either stream.
    let _ = writeln!(io::stderr(), "Support log: {}", session.path().display());
    flush_streams();
    let handle = session
        .file
        .as_ref()
        .expect("new session file")
        .as_raw_handle();
    // If installation partially fails, Session::drop restores what succeeded.
    session.redirect.install_with(handle, set_handle)?;
    write_header(session.file.as_ref().expect("new session file"))?;
    // Cleanup is best effort and only happens after a new usable log exists.
    prune(&directory, session.path());
    Ok(session)
}

fn write_header(mut file: &File) -> io::Result<()> {
    writeln!(
        file,
        "LARP {} support log (UTF-8)",
        env!("CARGO_PKG_VERSION")
    )?;
    writeln!(
        file,
        "stdout + stderr redirected directly; existing tracing timestamps preserved"
    )?;
    writeln!(
        file,
        "May contain paths, usernames and game metadata; review/redact before sharing."
    )?;
    writeln!(
        file,
        "Native output and abrupt termination may bypass capture.\n"
    )
}

impl Drop for Session {
    fn drop(&mut self) {
        flush_streams();
        if let Err(error) = self.redirect.restore_with(set_handle) {
            if let Some(mut file) = self.file.as_ref() {
                let _ = writeln!(file, "Support log: cannot restore standard handle: {error}");
            }
        }
        if self.redirect.ever_installed {
            // A detached/native writer can cache GetStdHandle's value before
            // restoration and use it afterwards. Even a successful restore
            // cannot prove quiescence; leave this one handle valid until Windows
            // closes process handles at exit rather than risk handle reuse.
            if let Some(file) = self.file.take() {
                std::mem::forget(file);
            }
        }
        // If never installed, File closes normally without any cached users.
    }
}

fn flush_streams() {
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
}

fn set_handle(which: u32, handle: RawHandle) -> io::Result<()> {
    // SAFETY: only STD_OUTPUT_HANDLE / STD_ERROR_HANDLE are passed. `handle`
    // is either a File owned by Session or a borrowed value from GetStdHandle
    // (including NULL for an absent original); SetStdHandle takes no ownership.
    if unsafe { SetStdHandle(which, handle) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Redirect {
    stdout: RawHandle,
    stderr: RawHandle,
    stdout_changed: bool,
    stderr_changed: bool,
    ever_installed: bool,
}

impl Redirect {
    fn original() -> io::Result<Self> {
        // SAFETY: documented query of the process's two standard handles. These
        // values are borrowed, and are never converted to owned File handles.
        let stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if stdout == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: same as above. NULL is valid for a process without a console
        // and must be restored as NULL, not treated as an owned handle.
        let stderr = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        if stderr == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            stdout,
            stderr,
            stdout_changed: false,
            stderr_changed: false,
            ever_installed: false,
        })
    }

    fn install_with(
        &mut self,
        file: RawHandle,
        mut set: impl FnMut(u32, RawHandle) -> io::Result<()>,
    ) -> io::Result<()> {
        set(STD_OUTPUT_HANDLE, file)?;
        self.stdout_changed = true;
        self.ever_installed = true;
        set(STD_ERROR_HANDLE, file)?;
        self.stderr_changed = true;
        Ok(())
    }

    fn restore_with(
        &mut self,
        mut set: impl FnMut(u32, RawHandle) -> io::Result<()>,
    ) -> io::Result<()> {
        let stdout = if self.stdout_changed {
            set(STD_OUTPUT_HANDLE, self.stdout).inspect(|()| self.stdout_changed = false)
        } else {
            Ok(())
        };
        // Always attempt both restores, even if restoring stdout failed.
        let stderr = if self.stderr_changed {
            set(STD_ERROR_HANDLE, self.stderr).inspect(|()| self.stderr_changed = false)
        } else {
            Ok(())
        };
        stdout.and(stderr)
    }
}

fn package_root(exe: &Path) -> io::Result<PathBuf> {
    if !exe.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "executable path is not absolute",
        ));
    }
    let parent = exe
        .parent()
        .ok_or_else(|| io::Error::other("no executable directory"))?;
    if parent
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    {
        parent
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| io::Error::other("no package directory"))
    } else {
        Ok(parent.to_path_buf())
    }
}

fn outside_repo(path: &Path) -> io::Result<()> {
    larp_core::ensure_outside_repo(path).map_err(io::Error::other)
}

fn pin_directory(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        // Query attributes without requiring directory-list permission. Allow
        // ordinary ancestor users (Explorer/indexers) to retain write handles;
        // omit delete sharing only to pin against rename/removal during cleanup.
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other(format!(
            "not an ordinary directory: {}",
            path.display()
        )));
    }
    Ok(file)
}

fn pin_directories(directory: &Path) -> io::Result<Vec<(PathBuf, File)>> {
    let mut pins = Vec::new();
    // A parent is pinned before opening its child. OPEN_REPARSE_POINT checks
    // the child itself, and holding the parent prevents a junction swap there.
    for ancestor in directory.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match pin_directory(ancestor) {
            Ok(file) => pins.push((ancestor.to_path_buf(), file)),
            Err(error) if ancestor == directory && error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(pins)
}

fn validate_directory(directory: &Path) -> io::Result<()> {
    outside_repo(directory)?;
    // Do not accept a log directory (or an existing ancestor) that redirects
    // through a symlink/junction/reparse point. No recursive creation/deletion.
    for ancestor in directory.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata)
                if !metadata.is_dir()
                    || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
            {
                return Err(io::Error::other(format!(
                    "not an ordinary directory: {}",
                    ancestor.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct LogKey {
    seconds: u64,
    nanos: u32,
    pid: u32,
    collision: u16,
}

fn log_name(key: LogKey) -> String {
    format!(
        "{PREFIX}{:020}-{:09}-{:010}-{:04}.txt",
        key.seconds, key.nanos, key.pid, key.collision
    )
}

fn owned_key(name: &OsStr, regular: bool, reparse: bool) -> Option<LogKey> {
    if !regular || reparse {
        return None;
    }
    let text = name.to_str()?.strip_prefix(PREFIX)?.strip_suffix(".txt")?;
    let fields: Vec<_> = text.split('-').collect();
    if fields.len() != 4
        || !fields.iter().zip([20, 9, 10, 4]).all(|(field, width)| {
            field.len() == width && field.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return None;
    }
    let key = LogKey {
        seconds: fields[0].parse().ok()?,
        nanos: fields[1].parse().ok()?,
        pid: fields[2].parse().ok()?,
        collision: fields[3].parse().ok()?,
    };
    (key.nanos < 1_000_000_000 && key.pid != 0 && key.collision <= MAX_COLLISION).then_some(key)
}

fn create_unique<T>(
    directory: &Path,
    seconds: u64,
    nanos: u32,
    pid: u32,
    mut create: impl FnMut(&Path) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    for collision in 0..=MAX_COLLISION {
        let path = directory.join(log_name(LogKey {
            seconds,
            nanos,
            pid,
            collision,
        }));
        match create(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "all support log names for this process/timestamp already exist",
    ))
}

fn stale_logs(mut logs: Vec<(LogKey, PathBuf)>, current: &Path) -> Vec<PathBuf> {
    logs.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    // Keep the current file even if wall-clock time moved backwards. With the
    // current file, at most two owned historical files are retained.
    logs.into_iter()
        .filter(|(_, path)| path != current)
        .skip(MAX_FILES - 1)
        .map(|(_, path)| path)
        .collect()
}

fn prune(directory: &Path, current: &Path) {
    if validate_directory(directory).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut logs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if let Some(key) = owned_key(
            &entry.file_name(),
            metadata.is_file(),
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        ) {
            logs.push((key, path));
        }
    }
    for path in stale_logs(logs, current) {
        // Recheck the directory, source policy and entry without following an
        // entry reparse point. remove_file never recursively visits directories.
        if validate_directory(directory).is_err() || outside_repo(&path).is_err() {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if owned_key(
            path.file_name().unwrap_or_default(),
            metadata.is_file(),
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        )
        .is_some()
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "run alone in staged child process"]
    fn subprocess_capture_probe() {
        // Parent stages this test executable under an artifact package/bin and
        // invokes just this test with --nocapture --test-threads=1. Never run
        // alongside other tests: standard handles and the logger are global.
        let session =
            start().expect("staged executable must create a support log outside the repo");
        let path = session.path().to_path_buf();
        larp_core::logging::init_plain();
        println!("support-probe stdout: café 日本語 🦀");
        eprintln!("support-probe stderr: naïve Ελληνικά");
        tracing::info!("support-probe tracing info marker");
        std::thread::scope(|scope| {
            for thread in 0..4 {
                scope.spawn(move || {
                    for line in 0..100 {
                        eprintln!("support-probe thread={thread} line={line:03}");
                    }
                });
            }
        });
        drop(session);
        println!("support-probe restored stdout marker");
        eprintln!("support-probe restored stderr marker");
        let text = fs::read_to_string(&path).expect("captured output must be UTF-8");
        assert!(text.contains("support-probe stdout: café 日本語 🦀"));
        assert!(text.contains("support-probe stderr: naïve Ελληνικά"));
        assert!(text.contains("support-probe tracing info marker"));
        assert!(
            !text.contains('\u{1b}'),
            "plain tracing must not emit ANSI escapes"
        );
        assert!(!text.contains("support-probe restored stdout marker"));
        assert!(!text.contains("support-probe restored stderr marker"));
        for thread in 0..4 {
            for line in 0..100 {
                let marker = format!("support-probe thread={thread} line={line:03}");
                assert_eq!(
                    text.lines()
                        .filter(|candidate| *candidate == marker)
                        .count(),
                    1,
                    "missing/duplicate {marker}"
                );
            }
        }
        println!("support-probe captured file: {}", path.display());
        // Leave the owned log for independent parent inspection.
    }

    fn key(seconds: u64) -> LogKey {
        LogKey {
            seconds,
            nanos: 123,
            pid: 42,
            collision: 0,
        }
    }

    #[test]
    fn package_paths_are_independent_of_the_working_directory() {
        assert_eq!(
            package_root(Path::new(r"C:\package\bin\larp.exe")).unwrap(),
            Path::new(r"C:\package")
        );
        assert_eq!(
            package_root(Path::new(r"C:\package\BIN\larp.exe")).unwrap(),
            Path::new(r"C:\package")
        );
        assert_eq!(
            package_root(Path::new(r"C:\portable\larp.exe")).unwrap(),
            Path::new(r"C:\portable")
        );
        assert_eq!(
            package_root(Path::new(r"C:\binary\larp.exe")).unwrap(),
            Path::new(r"C:\binary")
        );
        assert!(package_root(Path::new("larp.exe")).is_err());
    }

    #[test]
    fn ownership_requires_the_entire_exact_name_and_regular_nonreparse_file() {
        let name = log_name(key(123));
        assert_eq!(
            name,
            "larp-support-00000000000000000123-000000123-0000000042-0000.txt"
        );
        assert_eq!(owned_key(OsStr::new(&name), true, false), Some(key(123)));
        assert!(owned_key(OsStr::new(&name), false, false).is_none());
        assert!(owned_key(OsStr::new(&name), true, true).is_none());
        for bad in [
            "larp.log".to_owned(),
            "support-log-123.txt".to_owned(),
            name.replace("larp-support-", "LARP-support-"),
            name.replace(".txt", ".txt.bak"),
            name.replace(".txt", ".TXT"),
            name.replace("000000123", "1000000000"),
            name.replace("0000000042", "0000000000"),
            name.replace("0000000042", "4294967296"),
            name.replace("00000000000000000123", "18446744073709551616"),
            name.replace("0000.txt", "+001.txt"),
            name.replace("0000.txt", "00000.txt"),
            name.replace("0000.txt", "0001-extra.txt"),
        ] {
            assert!(
                owned_key(OsStr::new(&bad), true, false).is_none(),
                "accepted {bad}"
            );
        }
    }

    #[test]
    fn names_roundtrip_range_boundaries() {
        let largest = LogKey {
            seconds: u64::MAX,
            nanos: 999_999_999,
            pid: u32::MAX,
            collision: MAX_COLLISION,
        };
        assert_eq!(
            owned_key(OsStr::new(&log_name(largest)), true, false),
            Some(largest)
        );
        let smallest = LogKey {
            seconds: 0,
            nanos: 0,
            pid: 1,
            collision: 0,
        };
        assert_eq!(
            owned_key(OsStr::new(&log_name(smallest)), true, false),
            Some(smallest)
        );
    }

    #[test]
    fn retention_keeps_current_and_two_newest_owned_historical_files() {
        let logs: Vec<_> = [1, 5, 2, 4, 3]
            .map(|seconds| (key(seconds), PathBuf::from(log_name(key(seconds)))))
            .into();
        let current = PathBuf::from(log_name(key(1)));
        assert_eq!(
            stale_logs(logs, &current),
            vec![
                PathBuf::from(log_name(key(3))),
                PathBuf::from(log_name(key(2)))
            ]
        );
        assert!(stale_logs(vec![(key(1), current.clone())], &current).is_empty());
        assert!(stale_logs(Vec::new(), &current).is_empty());
    }

    #[test]
    fn collisions_use_create_new_candidates_without_replacing_existing_files() {
        let directory = Path::new(r"C:\support-tests\logs");
        let mut attempts = 0;
        let (path, value) = create_unique(directory, 123, 123, 42, |path| {
            let parsed = owned_key(path.file_name().unwrap(), true, false).unwrap();
            assert_eq!(parsed.collision, attempts);
            attempts += 1;
            if parsed.collision < 2 {
                Err(io::ErrorKind::AlreadyExists.into())
            } else {
                Ok(7)
            }
        })
        .unwrap();
        assert_eq!(attempts, 3);
        assert_eq!(value, 7);
        assert_eq!(
            owned_key(path.file_name().unwrap(), true, false)
                .unwrap()
                .collision,
            2
        );
    }

    #[test]
    fn creation_failures_stop_immediately_and_exhaustion_is_bounded() {
        let mut attempts = 0;
        let result = create_unique(Path::new(r"C:\support-tests\logs"), 1, 0, 1, |_| {
            attempts += 1;
            Err::<(), _>(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(attempts, 1);
        let mut attempts = 0;
        let result = create_unique(Path::new(r"C:\support-tests\logs"), 1, 0, 1, |_| {
            attempts += 1;
            Err::<(), _>(io::ErrorKind::AlreadyExists.into())
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(attempts, usize::from(MAX_COLLISION) + 1);
    }

    fn redirect() -> Redirect {
        Redirect {
            stdout: std::ptr::null_mut(),
            stderr: INVALID_HANDLE_VALUE,
            stdout_changed: false,
            stderr_changed: false,
            ever_installed: false,
        }
    }

    #[test]
    fn partial_redirect_restores_only_the_successfully_changed_stream() {
        let mut redirect = redirect();
        let mut calls = Vec::new();
        let error = redirect
            .install_with(std::ptr::null_mut(), |which, _| {
                calls.push(which);
                if which == STD_ERROR_HANDLE {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        redirect
            .restore_with(|which, handle| {
                calls.push(which);
                assert_eq!(handle, redirect_stdout());
                Ok(())
            })
            .unwrap();
        assert_eq!(
            calls,
            [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE]
        );
        assert!(!redirect.stdout_changed && !redirect.stderr_changed);
    }

    fn redirect_stdout() -> RawHandle {
        std::ptr::null_mut()
    }

    #[test]
    fn first_redirect_failure_does_not_restore_unchanged_handles() {
        let mut redirect = redirect();
        assert!(
            redirect
                .install_with(std::ptr::null_mut(), |_, _| Err(
                    io::ErrorKind::PermissionDenied.into()
                ))
                .is_err()
        );
        redirect
            .restore_with(|_, _| panic!("no handle changed"))
            .unwrap();
    }

    #[test]
    fn both_restores_are_attempted_after_one_fails() {
        let mut redirect = redirect();
        redirect
            .install_with(std::ptr::null_mut(), |_, _| Ok(()))
            .unwrap();
        let mut calls = Vec::new();
        assert!(
            redirect
                .restore_with(|which, handle| {
                    calls.push((which, handle));
                    if which == STD_OUTPUT_HANDLE {
                        Err(io::ErrorKind::PermissionDenied.into())
                    } else {
                        Ok(())
                    }
                })
                .is_err()
        );
        assert_eq!(
            calls,
            [
                (STD_OUTPUT_HANDLE, std::ptr::null_mut()),
                (STD_ERROR_HANDLE, INVALID_HANDLE_VALUE)
            ]
        );
        assert!(redirect.stdout_changed && !redirect.stderr_changed);
        redirect
            .restore_with(|which, _| {
                assert_eq!(which, STD_OUTPUT_HANDLE);
                Ok(())
            })
            .unwrap();
        assert!(!redirect.stdout_changed && !redirect.stderr_changed);
    }
}
