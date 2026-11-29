//! Atomic local export of one immutable, bounded retained-log snapshot.
//!
//! Call off the UI thread, after explicit SaveDialog authorization for a new
//! filename. `lines` must contain all retained lines, independent of the
//! current search/display page. This module never reads a cluster or clipboard.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

const MAX_LINES: usize = 20_000;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONTEXT_BYTES: usize = 16 * 1024;
const MAX_SOURCE_LABEL_BYTES: usize = 2 * 1024;
const TEMP_ATTEMPTS: usize = 32;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub use kithscope_core::log_session::ExportSnapshot as Snapshot;

/// Creates a new file without ever replacing an existing directory entry.
///
/// On Unix, the new file has owner-only 0600 permissions. Other platforms require their own ACL validation before
/// advertising equivalent privacy guarantees. Errors never include payloads or
/// destination/source paths. A failed write leaves an existing file unchanged.
pub fn write_snapshot_cancellable(
    path: &Path,
    snapshot: &Snapshot,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    check_cancelled(cancelled)?;
    let labels_valid = if snapshot.source_labels.is_empty() {
        snapshot.line_sources.is_empty()
    } else {
        snapshot.source_labels.len() <= kithscope_core::log_session::MAX_SESSION_SOURCES
            && snapshot.source_labels.iter().all(|label| {
                !label.is_empty()
                    && label.len() <= MAX_SOURCE_LABEL_BYTES
                    && !label.chars().any(char::is_control)
            })
            && snapshot.line_sources.len() == snapshot.lines.len()
            && snapshot
                .line_sources
                .iter()
                .all(|source| *source < snapshot.source_labels.len())
    };
    if !labels_valid
        || snapshot.context.len() > MAX_CONTEXT_BYTES
        || snapshot.lines.len() > MAX_LINES
        || snapshot
            .lines
            .iter()
            .try_fold(0_usize, |size, line| size.checked_add(line.len()))
            .is_none_or(|bytes| bytes > MAX_BYTES)
    {
        return Err("Export snapshot exceeds the retained-buffer safety limit.".into());
    }
    write_atomic_cancellable(path, cancelled, |writer| {
        check_cancelled_io(cancelled)?;
        writeln!(writer, "# Kithscope retained-buffer-only log export")?;
        writeln!(
            writer,
            "# Scope: all retained lines, regardless of search or displayed page."
        )?;
        writeln!(
            writer,
            "# Earlier/unavailable history is not included; this is not a complete historical archive."
        )?;
        write!(writer, "# Source: ")?;
        // Keep user-controlled context on one header line without changing logs.
        for ch in snapshot.context.chars() {
            check_cancelled_io(cancelled)?;
            if ch.is_control() {
                write!(writer, "{}", ch.escape_default())?;
            } else {
                write!(writer, "{ch}")?;
            }
        }
        writeln!(writer)?;
        writeln!(
            writer,
            "# Retained lines: {}; evicted earlier lines: {}; truncated lines: {}",
            snapshot.lines.len(),
            snapshot.evicted,
            snapshot.truncated
        )?;
        writeln!(
            writer,
            "# Log data follows; one newline is added per retained entry."
        )?;
        for (index, line) in snapshot.lines.iter().enumerate() {
            check_cancelled_io(cancelled)?;
            if !snapshot.source_labels.is_empty() {
                let label = &snapshot.source_labels[snapshot.line_sources[index]];
                write!(writer, "[{label}] ")?;
            }
            writer.write_all(line.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        Ok(())
    })
}

#[cfg(test)]
pub fn write_snapshot(path: &Path, snapshot: &Snapshot) -> Result<(), String> {
    write_snapshot_cancellable(path, snapshot, &AtomicBool::new(false))
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("Export cancelled; the previous destination was preserved.".into())
    } else {
        Ok(())
    }
}

fn check_cancelled_io(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Export cancelled",
        ))
    } else {
        Ok(())
    }
}

fn check_destination(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {
            Err("Choose a new file name; existing files are never replaced.".into())
        }
        Ok(_) => {
            Err("Choose a normal file; symlinks and special files cannot receive exports.".into())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("Cannot inspect the selected export destination.".into()),
    }
}

struct Temporary {
    path: PathBuf,
}
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn temporary(parent: &Path, cancelled: &AtomicBool) -> Result<(File, Temporary), String> {
    for _ in 0..TEMP_ATTEMPTS {
        check_cancelled(cancelled)?;
        let nonce = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(
            ".kithscope-log-export-{}-{nonce}.tmp",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        match options.open(&path) {
            Ok(file) => {
                return Ok((file, Temporary { path }));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                return Err(
                    "Cannot create a private export file in the selected directory.".into(),
                );
            }
        }
    }
    Err("Cannot reserve an export temporary file; choose another destination.".into())
}

fn write_atomic_cancellable(
    path: &Path,
    cancelled: &AtomicBool,
    render: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> Result<(), String> {
    check_cancelled(cancelled)?;
    if path.file_name().is_none() {
        return Err("Choose a file name for the export.".into());
    }
    check_destination(path)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (file, temporary) = temporary(parent, cancelled)?;
    // Declared after the cleanup guard, so the handle closes before unlinking on
    // every early return, including platforms that forbid deleting open files.
    let mut writer = BufWriter::new(file);
    let result = check_cancelled_io(cancelled)
        .and_then(|()| render(&mut writer))
        .and_then(|()| check_cancelled_io(cancelled))
        .and_then(|()| writer.flush())
        .and_then(|()| check_cancelled_io(cancelled))
        .and_then(|()| writer.get_ref().sync_all());
    if result.is_err() {
        // Discard buffered bytes rather than letting BufWriter::drop retry a
        // write after cancellation/failure. Close before the temp cleanup guard.
        drop(writer.into_parts());
        check_cancelled(cancelled)?;
        return Err("Cannot write the export; the previous destination was preserved.".into());
    }
    drop(writer);
    // Never open a destination or overwrite its directory entry. Hard-linking
    // publishes this complete sibling inode atomically only if `path` is absent.
    // The cleanup guard removes the temporary name after success and failure.
    check_destination(path)?;
    // Cancellation observed here prevents publication. A flag change after
    // this final check may race an already committed atomic link operation.
    check_cancelled(cancelled)?;
    publish_new_file(&temporary.path, path)?;
    Ok(())
}

fn publish_new_file(temporary: &Path, destination: &Path) -> Result<(), String> {
    fs::hard_link(temporary, destination).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            "Choose a new file name; a destination already exists and was preserved.".to_owned()
        } else {
            "Cannot publish the new export; existing files were preserved.".to_owned()
        }
    })
}

#[cfg(test)]
fn write_atomic(
    path: &Path,
    render: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> Result<(), String> {
    write_atomic_cancellable(path, &AtomicBool::new(false), render)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            for _ in 0..TEMP_ATTEMPTS {
                let n = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "kithscope-log-export-test-{}-{n}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(_) => panic!("cannot create export-test directory"),
                }
            }
            panic!("cannot reserve export-test directory");
        }
        fn file(&self) -> PathBuf {
            self.0.join("logs.txt")
        }
        fn entries(&self) -> usize {
            fs::read_dir(&self.0).unwrap().count()
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn snapshot() -> Snapshot {
        Snapshot {
            context: "original-cluster / namespace / original-uid / app · previous".into(),
            lines: vec!["retained first line".into(), "你好\tfinal line".into()],
            source_labels: Vec::new(),
            line_sources: Vec::new(),
            evicted: 12,
            truncated: 3,
        }
    }

    #[test]
    fn aggregate_full_raw_budget_exports_source_labels_without_reducing_retained_scope() {
        let directory = Directory::new();
        let data = Snapshot {
            context: "original-context / pod UID / 2 sources".into(),
            lines: vec!["a".repeat(MAX_BYTES / 2), "b".repeat(MAX_BYTES / 2)],
            source_labels: vec!["pod/main".into(), "pod/sidecar".into()],
            line_sources: vec![0, 1],
            evicted: 5,
            truncated: 0,
        };
        write_snapshot(&directory.file(), &data).unwrap();
        let text = fs::read_to_string(directory.file()).unwrap();
        assert!(text.contains("\n[pod/main] aaaa"));
        assert!(text.contains("\n[pod/sidecar] bbbb"));
        assert!(text.len() > MAX_BYTES);
        assert!(data.lines.iter().all(|raw| !raw.starts_with('[')));
    }

    #[test]
    fn aggregate_export_rejects_inconsistent_labels_and_forged_header_characters() {
        let directory = Directory::new();
        let mut data = snapshot();
        data.source_labels = vec!["pod/main".into()];
        assert!(write_snapshot(&directory.file(), &data).is_err());
        data.line_sources = vec![0, 1];
        assert!(write_snapshot(&directory.file(), &data).is_err());
        data.line_sources = vec![0, 0];
        data.source_labels[0] = "pod/main\nforged".into();
        assert!(write_snapshot(&directory.file(), &data).is_err());
        data.source_labels[0] = "x".repeat(MAX_SOURCE_LABEL_BYTES + 1);
        assert!(write_snapshot(&directory.file(), &data).is_err());
        assert_eq!(directory.entries(), 0);
    }

    #[test]
    fn complete_retained_snapshot_roundtrips_with_explicit_scope_and_counts() {
        let directory = Directory::new();
        write_snapshot(&directory.file(), &snapshot()).unwrap();
        let text = fs::read_to_string(directory.file()).unwrap();
        assert!(text.contains("all retained lines, regardless of search or displayed page"));
        assert!(text.contains("Earlier/unavailable history is not included"));
        assert!(text.contains("original-cluster / namespace / original-uid / app · previous"));
        assert!(text.contains("Retained lines: 2; evicted earlier lines: 12; truncated lines: 3"));
        assert!(text.ends_with("retained first line\n你好\tfinal line\n"));
        assert_eq!(directory.entries(), 1);
    }

    #[test]
    fn context_control_characters_cannot_forge_an_extra_header_line() {
        let directory = Directory::new();
        let mut data = snapshot();
        data.context = "context\n# forged\r\0".into();
        write_snapshot(&directory.file(), &data).unwrap();
        let text = fs::read_to_string(directory.file()).unwrap();
        assert!(text.contains("# Source: context\\n# forged\\r\\u{0}\n"));
        assert!(!text.contains("\n# forged"));
    }

    #[test]
    fn existing_normal_file_is_never_replaced() {
        let directory = Directory::new();
        fs::write(directory.file(), "original contents").unwrap();
        let error = write_snapshot(&directory.file(), &snapshot()).unwrap_err();
        assert!(error.contains("new file name"));
        assert_eq!(
            fs::read_to_string(directory.file()).unwrap(),
            "original contents"
        );
        assert_eq!(directory.entries(), 1);
    }

    #[test]
    fn render_failure_removes_partial_temporary_without_publishing() {
        let directory = Directory::new();
        let error = write_atomic(&directory.file(), |writer| {
            writer.write_all(b"sensitive partial output")?;
            writer.flush()?;
            Err(io::Error::other("sensitive error details"))
        })
        .unwrap_err();
        assert!(!error.contains("sensitive"));
        assert!(!directory.file().exists());
        assert_eq!(directory.entries(), 0);
    }

    #[test]
    fn concurrent_destination_created_during_render_is_preserved_and_temp_cleaned() {
        let directory = Directory::new();
        let path = directory.file();
        assert!(
            write_atomic(&path, |writer| {
                writer.write_all(b"new export")?;
                fs::write(&path, "concurrently created contents")?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "concurrently created contents"
        );
        assert_eq!(directory.entries(), 1);
    }

    #[test]
    fn atomic_publication_refuses_destination_created_after_preflight() {
        let directory = Directory::new();
        let path = directory.file();
        check_destination(&path).unwrap();
        let temp = directory.0.join("staged-complete-export");
        fs::write(&temp, "complete staged contents").unwrap();
        fs::write(&path, "concurrently created contents").unwrap();
        assert!(publish_new_file(&temp, &path).is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "concurrently created contents"
        );
        assert_eq!(
            fs::read_to_string(&temp).unwrap(),
            "complete staged contents"
        );
    }

    #[test]
    fn cancellation_before_work_creates_no_file_and_preserves_existing_target() {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(true);
        assert!(write_snapshot_cancellable(&directory.file(), &snapshot(), &cancelled).is_err());
        assert_eq!(directory.entries(), 0);
        fs::write(directory.file(), "original contents").unwrap();
        assert!(write_snapshot_cancellable(&directory.file(), &snapshot(), &cancelled).is_err());
        assert_eq!(
            fs::read_to_string(directory.file()).unwrap(),
            "original contents"
        );
        assert_eq!(directory.entries(), 1);
    }

    #[test]
    fn cancellation_after_partial_file_write_prevents_publication_and_cleans_temp() {
        let directory = Directory::new();
        let cancelled = AtomicBool::new(false);
        let error = write_atomic_cancellable(&directory.file(), &cancelled, |writer| {
            writer.write_all(b"new sensitive payload already written to temp")?;
            writer.flush()?;
            fs::write(directory.file(), "original contents")?;
            cancelled.store(true, Ordering::Release);
            Ok(())
        })
        .unwrap_err();
        assert!(error.contains("cancelled"));
        assert!(!error.contains("sensitive"));
        assert_eq!(
            fs::read_to_string(directory.file()).unwrap(),
            "original contents"
        );
        assert_eq!(directory.entries(), 1);
    }

    #[test]
    fn over_capacity_snapshot_preserves_existing_destination() {
        let directory = Directory::new();
        fs::write(directory.file(), "original").unwrap();
        let mut data = snapshot();
        data.lines = vec![String::new(); MAX_LINES + 1];
        assert!(write_snapshot(&directory.file(), &data).is_err());
        data.lines = vec!["x".repeat(MAX_BYTES + 1)];
        assert!(write_snapshot(&directory.file(), &data).is_err());
        assert_eq!(fs::read_to_string(directory.file()).unwrap(), "original");
        assert_eq!(directory.entries(), 1);
    }

    #[test]
    fn destination_changed_to_directory_before_commit_is_rejected_and_temp_cleaned() {
        let directory = Directory::new();
        let path = directory.file();
        assert!(
            write_atomic(&path, |writer| {
                writer.write_all(b"payload")?;
                fs::create_dir(&path)?;
                Ok(())
            })
            .is_err()
        );
        assert!(path.is_dir());
        assert_eq!(directory.entries(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn new_exports_have_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let directory = Directory::new();
        write_snapshot(&directory.file(), &snapshot()).unwrap();
        assert_eq!(
            fs::metadata(directory.file()).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn existing_and_dangling_symlinks_are_rejected_without_touching_target() {
        use std::os::unix::fs::symlink;
        let directory = Directory::new();
        let target = directory.0.join("original");
        fs::write(&target, "unchanged").unwrap();
        symlink(&target, directory.file()).unwrap();
        assert!(write_snapshot(&directory.file(), &snapshot()).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "unchanged");
        assert_eq!(directory.entries(), 2);
        fs::remove_file(&target).unwrap();
        assert!(write_snapshot(&directory.file(), &snapshot()).is_err());
        assert_eq!(directory.entries(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn fifo_destination_is_rejected_without_opening_or_blocking() {
        use std::os::unix::fs::FileTypeExt;
        let directory = Directory::new();
        assert!(
            std::process::Command::new("mkfifo")
                .arg("-m")
                .arg("600")
                .arg(directory.file())
                .status()
                .unwrap()
                .success()
        );
        assert!(write_snapshot(&directory.file(), &snapshot()).is_err());
        assert!(
            fs::symlink_metadata(directory.file())
                .unwrap()
                .file_type()
                .is_fifo()
        );
        assert_eq!(directory.entries(), 1);
    }
}
