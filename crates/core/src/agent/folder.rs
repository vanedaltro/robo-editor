//! A project's files, reached from an open handle of its folder, one step at a
//! time and never through a link. A project may come from anywhere, and a link
//! in it, or one that appears between a check and its use, could otherwise make
//! Solder read or write any file of the user.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU32, Ordering};

/// The names on the way to a file. Anything but plain names is refused.
fn names(path: &Path) -> Result<Vec<&std::ffi::OsStr>> {
    let all: Option<Vec<_>> = path.components().map(|c| if let Component::Normal(n) = c { Some(n) } else { None }).collect();
    all.filter(|n| !n.is_empty()).ok_or_else(|| Error::new(ErrorKind::InvalidInput, format!("{} is not a path inside the project.", path.display())))
}

fn linked(path: &Path) -> Error {
    Error::other(format!("{} is a link or leads through one, and these tools do not follow links.", path.display()))
}

fn temporary() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(".solder-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Up to `limit` bytes of a regular file. Pipes and devices could block for ever.
fn take(file: std::fs::File, path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(Error::other(format!("{} is {}.", path.display(), if meta.is_dir() { "a folder" } else { "not an ordinary file" })));
    }
    let mut out = Vec::new();
    file.take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(Error::new(ErrorKind::FileTooLarge, format!("{} is larger than {} MB, too large for these tools.", path.display(), limit >> 20)));
    }
    Ok(out)
}

#[cfg(unix)]
mod system {
    use super::*;
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    pub struct Folder(File);

    fn text(name: &OsStr) -> Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| Error::from(ErrorKind::InvalidInput))
    }

    fn done(code: libc::c_int) -> Result<libc::c_int> {
        if code < 0 { Err(Error::last_os_error()) } else { Ok(code) }
    }

    fn open(dir: &File, name: &CString, flags: libc::c_int) -> Result<File> {
        let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: the name ends in zero, and the new handle has no other owner.
        unsafe { done(libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o666 as libc::c_uint)).map(|fd| File::from_raw_fd(fd)) }
    }

    /// The type and permissions of what has this name, of a link itself.
    fn mode(dir: &File, name: &CString) -> Result<libc::mode_t> {
        // SAFETY: `stat` is plain data that the call fills in.
        unsafe {
            let mut s: libc::stat = std::mem::zeroed();
            done(libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut s, libc::AT_SYMLINK_NOFOLLOW)).map(|_| s.st_mode)
        }
    }

    fn is_link(dir: &File, name: &CString) -> bool {
        mode(dir, name).is_ok_and(|m| m & libc::S_IFMT == libc::S_IFLNK)
    }

    impl Folder {
        pub fn open(root: &Path) -> Result<Self> {
            File::open(root).map(Self)
        }

        /// The folder that holds `path`, and the last name.
        fn parent(&self, path: &Path, create: bool) -> Result<(File, CString)> {
            let mut names = names(path)?;
            let last = text(names.pop().unwrap_or_default())?;
            let mut dir = self.0.try_clone()?;
            for n in names {
                let n = text(n)?;
                if create {
                    // SAFETY: the name ends in zero. An existing folder is as good.
                    unsafe { libc::mkdirat(dir.as_raw_fd(), n.as_ptr(), 0o777) };
                }
                dir = open(&dir, &n, libc::O_RDONLY | libc::O_DIRECTORY).map_err(|e| if is_link(&dir, &n) { linked(path) } else { e })?;
            }
            Ok((dir, last))
        }

        pub fn read(&self, path: &Path, limit: u64) -> Result<Vec<u8>> {
            let (dir, name) = self.parent(path, false)?;
            // Without waiting, or a pipe would hold this up before it is refused.
            let file = open(&dir, &name, libc::O_RDONLY | libc::O_NONBLOCK).map_err(|e| if is_link(&dir, &name) { linked(path) } else { e })?;
            take(file, path, limit)
        }

        /// Puts a whole file in place at once, with the folders it needs.
        pub fn write(&self, path: &Path, bytes: &[u8]) -> Result<()> {
            let (dir, name) = self.parent(path, true)?;
            let old = mode(&dir, &name).ok();
            match old.map(|m| m & libc::S_IFMT) {
                None | Some(libc::S_IFREG) => {}
                Some(libc::S_IFLNK) => return Err(linked(path)),
                Some(_) => return Err(Error::other(format!("{} is not an ordinary file.", path.display()))),
            }
            let new = text(OsStr::new(&temporary()))?;
            let mut file = open(&dir, &new, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
            let filled = (|| {
                if let Some(m) = old {
                    // SAFETY: the handle is open.
                    done(unsafe { libc::fchmod(file.as_raw_fd(), m & 0o777) })?;
                }
                file.write_all(bytes)?;
                file.sync_all()?;
                // SAFETY: both names end in zero. This replaces a link; it does not follow it.
                done(unsafe { libc::renameat(dir.as_raw_fd(), new.as_ptr(), dir.as_raw_fd(), name.as_ptr()) })
            })();
            if filled.is_err() {
                // SAFETY: as above.
                unsafe { libc::unlinkat(dir.as_raw_fd(), new.as_ptr(), 0) };
            }
            filled.map(drop)
        }

        pub fn remove(&self, path: &Path) -> Result<()> {
            let (dir, name) = self.parent(path, false)?;
            // SAFETY: the name ends in zero. A link would go itself, not its target.
            done(unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) }).map(drop)
        }
    }
}

/// Without handles to start from, each step is checked just before its use.
/// That stops the links a project comes with, not a program that races with us.
#[cfg(not(unix))]
mod system {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    pub struct Folder(PathBuf);

    impl Folder {
        pub fn open(root: &Path) -> Result<Self> {
            Ok(Self(root.into()))
        }

        fn full(&self, path: &Path) -> Result<PathBuf> {
            let mut full = self.0.clone();
            for n in names(path)? {
                full.push(n);
                if fs::symlink_metadata(&full).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(linked(path));
                }
            }
            Ok(full)
        }

        pub fn read(&self, path: &Path, limit: u64) -> Result<Vec<u8>> {
            let full = self.full(path)?;
            if full.is_dir() {
                return Err(Error::other(format!("{} is a folder.", path.display())));
            }
            take(fs::File::open(full)?, path, limit)
        }

        pub fn write(&self, path: &Path, bytes: &[u8]) -> Result<()> {
            let full = self.full(path)?;
            let dir = full.parent().unwrap_or(&self.0);
            fs::create_dir_all(dir)?;
            let new = dir.join(temporary());
            let filled = (|| {
                let mut file = fs::File::create_new(&new)?;
                file.write_all(bytes)?;
                file.sync_all()?;
                drop(file);
                fs::rename(&new, &full)
            })();
            if filled.is_err() {
                let _ = fs::remove_file(&new);
            }
            filled
        }

        pub fn remove(&self, path: &Path) -> Result<()> {
            fs::remove_file(self.full(path)?)
        }
    }
}

pub use system::Folder;

impl Folder {
    /// The text of a file, or nothing where there is none.
    pub fn text(&self, path: &Path, limit: u64) -> anyhow::Result<Option<String>> {
        match self.read(path, limit) {
            Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| anyhow::anyhow!("{} is not a text file.", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
