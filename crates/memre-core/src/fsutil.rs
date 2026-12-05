//! File I/O for notes. The notes folder may contain files from elsewhere (a
//! cloned or synced repo), so reads and writes never follow symlinks and only
//! touch regular files.

use anyhow::{Context, Result, bail};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Notes larger than this aren't loaded.
pub const MAX_NOTE_BYTES: u64 = 8 * 1024 * 1024;

/// Is `path` itself a regular file (not a symlink, FIFO, device, …)?
pub fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

/// Does anything at all exist at `path`, including a dangling symlink?
pub fn path_taken(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(unix)]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    // O_NOFOLLOW: fail on a symlink. O_NONBLOCK: don't hang opening a FIFO
    // (it has no effect on regular files).
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

#[cfg(not(unix))]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    if fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(std::io::Error::other("is a symlink"));
    }
    File::open(path)
}

/// Read a note: only a regular file (checked on the opened handle, so it
/// can't be swapped in between) and at most [`MAX_NOTE_BYTES`].
pub fn read_note(path: &Path) -> Result<String> {
    let file = open_no_follow(path).with_context(|| format!("opening {} (symlinks aren't followed)", path.display()))?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        bail!("{} is not a regular file", path.display());
    }
    if meta.len() > MAX_NOTE_BYTES {
        bail!("{} is larger than {} MiB", path.display(), MAX_NOTE_BYTES / 1024 / 1024);
    }
    let mut text = String::new();
    // Bounded even if the file grows while we read it.
    file.take(MAX_NOTE_BYTES + 1).read_to_string(&mut text).with_context(|| format!("reading {}", path.display()))?;
    if text.len() as u64 > MAX_NOTE_BYTES {
        bail!("{} is larger than {} MiB", path.display(), MAX_NOTE_BYTES / 1024 / 1024);
    }
    Ok(text)
}

/// A fresh, unpredictable temp path next to `path` (hidden, so the vault
/// never mistakes it for a note).
fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("note");
    path.with_file_name(format!(".{name}.{}.memre-tmp", ulid::Ulid::generate()))
}

/// Replace `path` with `contents` atomically: write a new temp file (created
/// exclusively, so a planted file or symlink makes it fail rather than be
/// written through), keep the original's permissions, then rename over.
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    write_atomic_like(path, contents, path)
}

/// [`write_atomic`], taking permissions from `model` (e.g. a renamed note's
/// old path) instead of the file being replaced.
pub fn write_atomic_like(path: &Path, contents: &[u8], model: &Path) -> Result<()> {
    let tmp = temp_path(path);
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        if let Ok(meta) = fs::symlink_metadata(model)
            && meta.file_type().is_file()
        {
            file.set_permissions(meta.permissions())?;
        }
        file.write_all(contents)?;
        file.sync_all()?;
        // rename() replaces the directory entry; it never writes through a
        // symlink at `path`.
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.with_context(|| format!("writing {}", path.display()))
}

/// The oldest timestamp the filesystem has for `path`: its creation time
/// when known (and earlier), else its modification time.
pub fn earliest_time(path: &Path) -> Option<std::time::SystemTime> {
    let meta = fs::symlink_metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some(match meta.created() {
        Ok(created) if created < modified => created,
        _ => modified,
    })
}

/// The modification time of `path` (without following a symlink).
pub fn modified_time(path: &Path) -> Option<std::time::SystemTime> {
    fs::symlink_metadata(path).ok()?.modified().ok()
}

/// Put back a regular file's modification time, after a write that
/// shouldn't count as an edit (memre adding an `id`).
pub fn set_modified_time(path: &Path, time: std::time::SystemTime) -> Result<()> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new().write(true).custom_flags(libc::O_NOFOLLOW).open(path)
    };
    #[cfg(not(unix))]
    let file = OpenOptions::new().write(true).open(path);
    file.and_then(|f| f.set_modified(time)).with_context(|| format!("setting the time of {}", path.display()))
}

/// Create a new file; fails if anything (even a dangling symlink) is there.
pub fn write_new(path: &Path, contents: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    file.write_all(contents)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("memre-fs-{name}-{}", ulid::Ulid::generate()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn reads_refuse_symlinks_fifos_devices_and_huge_files() {
        let dir = temp_dir("read");
        fs::write(dir.join("ok.md"), "fine").unwrap();
        assert_eq!(read_note(&dir.join("ok.md")).unwrap(), "fine");

        std::os::unix::fs::symlink(dir.join("ok.md"), dir.join("link.md")).unwrap();
        assert!(read_note(&dir.join("link.md")).is_err());

        std::os::unix::fs::symlink("/dev/zero", dir.join("zero.md")).unwrap();
        assert!(read_note(&dir.join("zero.md")).is_err());
        // Even opened directly, a device isn't a regular file.
        assert!(read_note(Path::new("/dev/zero")).is_err());

        let fifo = dir.join("fifo.md");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(read_note(&fifo).is_err(), "a FIFO must fail, not hang");

        let big = dir.join("big.md");
        fs::write(&big, vec![b'a'; MAX_NOTE_BYTES as usize + 1]).unwrap();
        assert!(read_note(&big).unwrap_err().to_string().contains("larger than"));
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_keeps_permissions_and_replaces_symlinks_not_targets() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("write");
        let note = dir.join("private.md");
        fs::write(&note, "old").unwrap();
        fs::set_permissions(&note, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&note, b"new").unwrap();
        assert_eq!(fs::read_to_string(&note).unwrap(), "new");
        assert_eq!(fs::metadata(&note).unwrap().permissions().mode() & 0o777, 0o600);

        // A symlink at the destination is replaced, its target left alone.
        let victim = dir.join("victim.txt");
        fs::write(&victim, "untouched").unwrap();
        let link = dir.join("link.md");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        write_atomic(&link, b"x").unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
        assert!(is_regular_file(&link));

        // No temp files left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".memre-tmp")).collect();
        assert!(leftovers.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn write_new_refuses_dangling_symlinks() {
        let dir = temp_dir("new");
        let target = dir.join("would-be-created.txt");
        std::os::unix::fs::symlink(&target, dir.join("new.md")).unwrap();
        assert!(path_taken(&dir.join("new.md")));
        assert!(!dir.join("new.md").exists(), "exists() follows the dangling link");
        assert!(write_new(&dir.join("new.md"), b"x").is_err());
        assert!(!target.exists());
    }
}
