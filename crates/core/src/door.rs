//! How another program's assistant reaches a project that is open in the
//! desktop app: a socket in a folder that only this user can enter. The app
//! listens with [`Door`], and `solder-cli mcp --app` comes in with [`knock`]
//! and passes on what the client says, line by line.
//!
//! Each app has a socket of its own, named after its process. Both ends first
//! exchange one line, so that a client never lands in another project.

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Error, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

#[cfg(unix)]
pub use std::os::unix::net::UnixStream as Stream;
/// Never opened: see [`Door::open`].
#[cfg(not(unix))]
pub use std::net::TcpStream as Stream;

/// Clients at one time.
pub const MOST: usize = 4;
const PATIENCE: Duration = Duration::from_secs(5);
/// Nothing a client has to say in one message is longer.
const LONGEST_LINE: usize = 8 << 20;

/// The folder with the sockets, beside the assistant's settings.
pub fn folder() -> Result<PathBuf> {
    let file = crate::assistant::settings_file().context("this system has no folder for settings; set SOLDER_CONFIG_DIR")?;
    Ok(file.with_file_name("open"))
}

/// One line of the greeting. Reads byte by byte, since what follows is not ours.
fn line(from: &mut impl Read) -> std::io::Result<Value> {
    let mut out = Vec::new();
    let mut byte = [0];
    while out.len() < 1 << 16 {
        from.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            return Ok(serde_json::from_slice(&out)?);
        }
        out.push(byte[0]);
    }
    Err(ErrorKind::InvalidData.into())
}

/// What a client says. A line without an end must not fill the memory.
pub struct Lines {
    from: BufReader<Stream>,
    length: usize,
}

impl Lines {
    pub fn of(stream: Stream) -> Self {
        Self { from: BufReader::new(stream), length: 0 }
    }
}

impl Read for Lines {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.fill_buf()?.read(out)?;
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Lines {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.length > LONGEST_LINE {
            return Err(Error::new(ErrorKind::InvalidData, "a message is too long"));
        }
        self.from.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.length = match self.from.buffer()[..n].iter().rposition(|b| *b == b'\n') {
            Some(end) => n - end - 1,
            None => self.length + n,
        };
        self.from.consume(n);
    }
}

/// Lets clients in until it is dropped. That does not end those inside.
pub struct Door {
    #[cfg_attr(not(unix), allow(dead_code))]
    path: PathBuf,
    closed: Arc<AtomicBool>,
}

#[cfg(unix)]
mod system {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::UnixListener;

    /// Fails unless the folder is this user's and nobody else can enter it.
    fn private(dir: &Path) -> Result<()> {
        let meta = fs::symlink_metadata(dir)?;
        // SAFETY: this call cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.is_dir() || meta.uid() != me || meta.mode() & 0o077 != 0 {
            bail!("{} has to be a folder that only you can open. Delete it, and Solder makes a new one.", dir.display());
        }
        Ok(())
    }

    /// The process a socket belongs to.
    fn owner(path: &Path) -> Option<i32> {
        path.file_name()?.to_str()?.strip_suffix(".sock")?.split('-').next()?.parse().ok()
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only asks whether the process exists.
        unsafe { libc::kill(pid, 0) == 0 || Error::last_os_error().raw_os_error() != Some(libc::ESRCH) }
    }

    fn sockets(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| owner(p).is_some()).collect()
    }

    impl Door {
        /// Listens for clients that want this project. `enter` gets each one on
        /// a thread of its own and returns when it is done with it.
        pub fn open(dir: &Path, project: &Path, enter: impl Fn(Stream) + Send + Sync + 'static) -> Result<Self> {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
            private(dir)?;
            // Left behind by an app that crashed.
            sockets(dir).iter().filter(|p| owner(p).is_some_and(|pid| !alive(pid))).for_each(|p| drop(fs::remove_file(p)));
            let path = dir.join(format!("{}-{}.sock", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            // From an older process with the same number.
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(&path)
                .with_context(|| format!("Cannot listen at {}. If this path is very long, set SOLDER_CONFIG_DIR to a shorter folder", path.display()))?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            let closed = Arc::new(AtomicBool::new(false));
            let (stop, project, enter, inside) = (closed.clone(), project.to_path_buf(), Arc::new(enter), Arc::new(AtomicUsize::new(0)));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(stream) = stream else {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    };
                    let before = inside.fetch_add(1, Ordering::SeqCst);
                    // A few more are heard, to tell them that it is full.
                    if before >= 2 * MOST {
                        inside.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    }
                    let (stop, project, enter, inside) = (stop.clone(), project.clone(), enter.clone(), inside.clone());
                    std::thread::spawn(move || {
                        /// Also after a panic.
                        struct Leaves(Arc<AtomicUsize>);
                        impl Drop for Leaves {
                            fn drop(&mut self) {
                                self.0.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                        let _leaves = Leaves(inside);
                        if greet(&stream, &project, before >= MOST).is_ok_and(|ok| ok) && !stop.load(Ordering::SeqCst) {
                            enter(stream);
                        }
                    });
                }
            });
            Ok(Self { path, closed })
        }
    }

    fn greet(mut stream: &Stream, project: &Path, full: bool) -> Result<bool> {
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let asked = line(&mut stream)?;
        let ours = asked["solder"] == 1 && asked["project"].as_str().is_some_and(|p| Path::new(p) == project);
        let ok = ours && !full;
        writeln!(stream, "{}", json!({"ok": ok, "full": ours && full}))?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        Ok(ok)
    }

    impl Drop for Door {
        fn drop(&mut self) {
            self.closed.store(true, Ordering::SeqCst);
            // Wakes the thread that waits for the next client.
            let _ = Stream::connect(&self.path);
            let _ = fs::remove_file(&self.path);
        }
    }

    /// Finds the app that has this project open and lets assistants in.
    pub fn knock(dir: &Path, project: &Path) -> Result<Stream> {
        if dir.symlink_metadata().is_ok() {
            private(dir)?;
        }
        let full = std::cell::Cell::new(false);
        let ask = |path: &Path| -> Result<Option<Stream>> {
            let mut stream = Stream::connect(path)?;
            stream.set_read_timeout(Some(PATIENCE))?;
            stream.set_write_timeout(Some(PATIENCE))?;
            writeln!(stream, "{}", json!({"solder": 1, "project": project.to_str().context("the folder's name is not text")?}))?;
            let answer = line(&mut stream)?;
            full.set(full.get() || answer["full"] == true);
            stream.set_read_timeout(None)?;
            stream.set_write_timeout(None)?;
            Ok((answer["ok"] == true).then_some(stream))
        };
        // The newest first, if two apps have the same project open.
        let mut all = sockets(dir);
        all.sort_by_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
        if let Some(stream) = all.iter().find_map(|p| ask(p).ok().flatten()) {
            return Ok(stream);
        }
        if full.get() {
            bail!("{MOST} programs are already connected to {} in Solder, which is the most. End one of them, or press Assistant and then Others in Solder and disconnect one", project.display());
        }
        bail!("no Solder window lets assistants into {}. Open the project in Solder, press Assistant, and switch on \"Let other assistants connect\"", project.display())
    }
}

#[cfg(unix)]
pub use system::knock;

#[cfg(not(unix))]
const MISSING: &str = "assistants cannot connect to the open app on Windows yet. Use solder-cli mcp without --app";

#[cfg(not(unix))]
impl Door {
    pub fn open(_: &Path, _: &Path, _: impl Fn(Stream) + Send + Sync + 'static) -> Result<Self> {
        bail!(MISSING)
    }
}

#[cfg(not(unix))]
pub fn knock(_: &Path, _: &Path) -> Result<Stream> {
    bail!(MISSING)
}

/// Passes everything on in both directions until the app or the client is done.
pub fn relay(stream: Stream, mut input: impl Read + Send + 'static, mut output: impl Write) -> Result<()> {
    let mut to = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut input, &mut to);
        // The app ends its side once it has answered.
        let _ = to.shutdown(std::net::Shutdown::Write);
    });
    let (mut from, mut part) = (stream, vec![0; 1 << 16]);
    loop {
        match from.read(&mut part) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                output.write_all(&part[..n])?;
                output.flush()?;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            // The app was closed or cut the client off.
            Err(e) if e.kind() == ErrorKind::ConnectionReset => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Says its name and then repeats what it hears.
    fn echo(dir: &Path, project: &str, name: &'static str) -> Door {
        Door::open(dir, Path::new(project), move |mut s| {
            let _ = writeln!(s, "{name}");
            let mut lines = Lines::of(s.try_clone().unwrap());
            let mut text = String::new();
            while lines.read_line(&mut text).is_ok_and(|n| n > 0) {
                let _ = s.write_all(text.as_bytes());
                text.clear();
            }
        }).unwrap()
    }

    fn talk(dir: &Path, project: &str, text: &'static str) -> Result<String> {
        let mut out = Vec::new();
        relay(knock(dir, Path::new(project))?, text.as_bytes(), &mut out)?;
        Ok(String::from_utf8(out)?)
    }

    #[test]
    fn a_client_reaches_the_app_with_its_project_and_no_other() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("open");
        assert!(talk(&dir, "/a", "").unwrap_err().to_string().contains("switch on"));
        let (_a, b) = (echo(&dir, "/a", "A"), echo(&dir, "/b", "B"));
        assert_eq!(talk(&dir, "/a", "one\ntwo\n").unwrap(), "A\none\ntwo\n");
        assert_eq!(talk(&dir, "/b", "x\n").unwrap(), "B\nx\n");
        assert!(talk(&dir, "/c", "x\n").is_err());
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        drop(b);
        assert!(talk(&dir, "/b", "").is_err(), "closed");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn sockets_of_a_crashed_app_are_passed_over_and_cleaned_up() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("open");
        drop(echo(&dir, "/a", "A"));
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        let stale = dir.join(format!("{}-0.sock", gone.id()));
        drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
        assert!(stale.exists() && talk(&dir, "/a", "").is_err());
        let _a = echo(&dir, "/a", "A");
        assert!(!stale.exists());
        assert_eq!(talk(&dir, "/a", "").unwrap(), "A\n");
    }

    #[test]
    fn a_folder_that_others_can_enter_is_refused_on_both_sides() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("open");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Door::open(&dir, Path::new("/a"), |_| {}).is_err() && knock(&dir, Path::new("/a")).is_err());
        let link = base.path().join("link");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(Door::open(&link, Path::new("/a"), |_| {}).is_err(), "a link could lead anywhere");
    }

    #[test]
    fn a_line_without_an_end_is_cut_off() {
        let (mut a, b) = Stream::pair().unwrap();
        std::thread::spawn(move || {
            let _ = a.write_all(b"ok\n");
            while a.write_all(&[b'x'; 65536]).is_ok() {}
        });
        let mut lines = Lines::of(b).split(b'\n');
        assert_eq!(lines.next().unwrap().unwrap(), b"ok");
        assert!(lines.next().unwrap().is_err());
    }

    #[test]
    fn only_so_many_clients_come_in_at_once() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("open");
        let _a = echo(&dir, "/a", "A");
        let inside: Vec<Stream> = (0..MOST).map(|_| knock(&dir, Path::new("/a")).unwrap()).collect();
        let why = |project: &str| knock(&dir, Path::new(project)).unwrap_err().to_string();
        assert!(why("/a").contains("already connected") && why("/b").contains("switch on"), "{} {}", why("/a"), why("/b"));
        drop(inside);
        let end = std::time::Instant::now() + PATIENCE;
        while knock(&dir, Path::new("/a")).is_err() {
            assert!(std::time::Instant::now() < end, "a place becomes free again");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
