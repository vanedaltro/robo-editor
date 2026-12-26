//! The part of `std::fs` that Solder uses, kept in memory.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Error, ErrorKind, Result};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The text of a file, or `None` for a folder. Children follow their folder.
type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;

static TREE: Mutex<Tree> = Mutex::new(BTreeMap::new());

fn tree() -> MutexGuard<'static, Tree> {
    TREE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One name for each place: from the root, without `.` and `..`.
fn place(path: impl AsRef<Path>) -> PathBuf {
    path.as_ref().components().fold(PathBuf::from("/"), |mut p, c| {
        match c {
            Component::Normal(name) => p.push(name),
            Component::ParentDir => drop(p.pop()),
            _ => {}
        }
        p
    })
}

fn missing() -> Error {
    Error::new(ErrorKind::NotFound, "there is no such file or folder")
}

fn folder(t: &Tree, path: &Path) -> bool {
    path.parent().is_none() || matches!(t.get(path), Some(None))
}

/// The folder a new file or folder goes into has to be there.
fn room(t: &Tree, path: &Path) -> Result<()> {
    if path.parent().is_some_and(|p| folder(t, p)) { Ok(()) } else { Err(missing()) }
}

pub fn is_file(path: impl AsRef<Path>) -> bool {
    matches!(tree().get(&place(path)), Some(Some(_)))
}

pub fn is_dir(path: impl AsRef<Path>) -> bool {
    folder(&tree(), &place(path))
}

pub fn canonicalize(path: impl AsRef<Path>) -> Result<PathBuf> {
    let path = place(path);
    if is_file(&path) || is_dir(&path) { Ok(path) } else { Err(missing()) }
}

pub fn read(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    tree().get(&place(path)).cloned().flatten().ok_or_else(missing)
}

pub fn read_to_string(path: impl AsRef<Path>) -> Result<String> {
    String::from_utf8(read(path)?).map_err(|_| Error::new(ErrorKind::InvalidData, "the file is not text"))
}

pub fn write(path: impl AsRef<Path>, data: impl AsRef<[u8]>) -> Result<()> {
    let (mut t, path) = (tree(), place(path));
    room(&t, &path)?;
    if folder(&t, &path) {
        return Err(Error::new(ErrorKind::IsADirectory, "this is a folder"));
    }
    t.insert(path, Some(data.as_ref().to_vec()));
    Ok(())
}

pub fn remove_file(path: impl AsRef<Path>) -> Result<()> {
    let (mut t, path) = (tree(), place(path));
    if !matches!(t.get(&path), Some(Some(_))) {
        return Err(missing());
    }
    t.remove(&path);
    Ok(())
}

pub fn create_dir(path: impl AsRef<Path>) -> Result<()> {
    let (mut t, path) = (tree(), place(path));
    if path.parent().is_none() || t.contains_key(&path) {
        return Err(Error::new(ErrorKind::AlreadyExists, "this name is taken"));
    }
    room(&t, &path)?;
    t.insert(path, None);
    Ok(())
}

pub fn create_dir_all(path: impl AsRef<Path>) -> Result<()> {
    let path = place(path);
    let above: Vec<&Path> = path.ancestors().collect();
    above.into_iter().rev().filter(|p| !is_dir(p)).try_for_each(create_dir)
}

pub struct Metadata(u64);

impl Metadata {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.0
    }
}

pub fn metadata(path: impl AsRef<Path>) -> Result<Metadata> {
    let path = place(path);
    if is_dir(&path) { Ok(Metadata(0)) } else { Ok(Metadata(read(path)?.len() as u64)) }
}

/// Open for writing at the end.
pub struct File(PathBuf);

impl File {
    pub fn create_new(path: impl AsRef<Path>) -> Result<File> {
        let path = path.as_ref();
        if is_file(path) || is_dir(path) {
            return Err(Error::new(ErrorKind::AlreadyExists, "this name is taken"));
        }
        write(path, "").map(|_| File(path.into()))
    }
}

impl std::io::Write for File {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        write(&self.0, [read(&self.0)?, data.to_vec()].concat())?;
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

pub struct FileType(bool);

impl FileType {
    pub fn is_dir(&self) -> bool {
        self.0
    }
    pub fn is_file(&self) -> bool {
        !self.0
    }
}

pub struct DirEntry {
    path: PathBuf,
    folder: bool,
}

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }
    pub fn file_name(&self) -> OsString {
        self.path.file_name().unwrap_or_default().into()
    }
    pub fn file_type(&self) -> Result<FileType> {
        Ok(FileType(self.folder))
    }
}

pub fn read_dir(path: impl AsRef<Path>) -> Result<std::vec::IntoIter<Result<DirEntry>>> {
    let (t, path) = (tree(), place(path));
    if !folder(&t, &path) {
        return Err(missing());
    }
    let inside = t.iter().filter(|(p, _)| p.parent() == Some(&path));
    Ok(inside.map(|(p, text)| Ok(DirEntry { path: p.clone(), folder: text.is_none() })).collect::<Vec<_>>().into_iter())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_behaves_like_a_disk() {
        let root = Path::new("/memory-test");
        assert!(write(root.join("a"), "x").is_err(), "no folder yet");
        create_dir_all(root.join("src/deep")).unwrap();
        create_dir_all(root.join("src/deep")).unwrap();
        assert!(create_dir(root.join("src")).is_err());
        write(root.join("src/./deep/../main.cpp"), "int a;").unwrap();
        assert_eq!(read_to_string(root.join("src/main.cpp")).unwrap(), "int a;");
        assert_eq!(metadata(root.join("src/main.cpp")).unwrap().len(), 6);
        assert!(File::create_new(root.join("src/main.cpp")).is_err() && File::create_new(root.join("src/b.h")).is_ok());
        assert!(write(root.join("src"), "x").is_err() && read(root.join("src")).is_err());
        use std::io::Write as _;
        let mut file = File::create_new(root.join("src/c.h")).unwrap();
        file.write_all(b"int ").and_then(|_| file.write_all(b"c;")).unwrap();
        assert_eq!(read(root.join("src/c.h")).unwrap(), b"int c;");
        remove_file(root.join("src/c.h")).unwrap();
        assert!(read_dir(root).unwrap().flatten().any(|e| e.path() == root.join("src")));
        let names = |p: &str| read_dir(root.join(p)).map(|d| d.flatten().map(|e| {
            let t = e.file_type().unwrap();
            assert!(t.is_file() != t.is_dir());
            (e.file_name().into_string().unwrap(), t.is_dir())
        }).collect::<Vec<_>>());
        assert_eq!(names("src").unwrap(), [("b.h".into(), false), ("deep".into(), true), ("main.cpp".into(), false)]);
        assert!(names("src/b.h").is_err() && names("none").is_err());
        remove_file(root.join("src/b.h")).unwrap();
        assert!(!is_file(root.join("src/b.h")) && remove_file(root.join("src")).is_err());
        assert_eq!(canonicalize("/memory-test/src/..").unwrap(), root);
    }
}
