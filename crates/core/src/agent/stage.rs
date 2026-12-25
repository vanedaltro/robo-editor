//! Where a program is compiled and run for a model: a copy of the project in a
//! temporary folder of its own.
//!
//! The project may contain links and files with passwords. The copy has no
//! links, and placeholders for the passwords, so what runs cannot give them
//! away. What Solder writes there lies apart from what the program may write,
//! or else the program could leave a link in the way of the next run.

use super::files::is_secret;
use super::folder::Folder;
use crate::project::{Kind, Node, Project, is_source};
use anyhow::{Context as _, Result, bail};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use toml::{Table, Value};

/// Of one file, such as an image that is built in, and of all together.
const LARGEST: u64 = 16 << 20;
const MOST: u64 = 128 << 20;
/// Libraries for displays come with fonts of 40 MB.
const LARGEST_LIBRARY: u64 = 64 << 20;
const MOST_LIBRARIES: u64 = 256 << 20;

pub struct Stage {
    dir: PathBuf,
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Stage {
    pub fn new() -> Result<Self> {
        let base = std::env::temp_dir().canonicalize().context("There is no folder for temporary files")?;
        for n in 0..100 {
            let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().subsec_nanos();
            let dir = base.join(format!("solder-{}-{now:x}-{n}", std::process::id()));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut new = fs::DirBuilder::new();
            // Other users share this place on some systems.
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
            // Fails if it exists, so nobody can have prepared it.
            match new.create(&dir) {
                Ok(()) => {
                    let stage = Self { dir };
                    for part in [stage.code(), stage.free(), stage.cargo(), stage.home()] {
                        fs::create_dir(part)?;
                    }
                    return Ok(stage);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e).context("Cannot make a temporary folder"),
            }
        }
        bail!("Cannot make a temporary folder.")
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
    /// The copy, which only Solder writes.
    pub fn code(&self) -> PathBuf {
        self.dir.join("code")
    }
    /// For what compilers put down in between. Solder writes nothing here.
    pub fn free(&self) -> PathBuf {
        self.dir.join("free")
    }
    /// Cargo's home while it compiles: packages, but no credentials.
    pub fn cargo(&self) -> PathBuf {
        self.dir.join("cargo")
    }
    /// An empty home folder for what runs with network. Nothing writes here.
    pub fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    /// Brings the copy up to date. Also returns the files with placeholders.
    pub fn fill(&self, folder: &Folder, project: &Project) -> Result<(Project, Vec<String>)> {
        if project.kind == Kind::Rust
            && let Some(text) = folder.text(Path::new("Cargo.toml"), LARGEST)?
            && let Ok(manifest) = text.parse::<Table>()
            && let Some(path) = outside(&Value::Table(manifest))
        {
            bail!("Cargo.toml uses {path}, which lies outside the project. These tools simulate only what is in the project folder, so ask the user to simulate it in Solder.");
        }
        let root = self.code();
        let (mut kept, mut masked, mut total) = (HashSet::new(), Vec::new(), 0);
        let mut nodes = project.tree();
        while let Some(Node { path, is_dir, children, .. }) = nodes.pop() {
            nodes.extend(children);
            let Ok(relative) = path.strip_prefix(&project.root) else { continue };
            if is_dir {
                continue;
            }
            // Links, pipes and huge files are left out; the compiler names what it misses.
            let Ok(mut bytes) = folder.read(relative, LARGEST) else { continue };
            total += bytes.len() as u64;
            if total > MOST {
                bail!("The project holds more than {} MB, too much to copy for a simulation. Ask the user to simulate it in Solder.", MOST >> 20);
            }
            let name = relative.file_name().unwrap_or_default().to_string_lossy();
            if is_secret(&name) {
                bytes = placeholders(&bytes, is_source(&PathBuf::from(name.to_lowercase())));
                masked.push(super::files::shown(&project.root, &path));
            } else if relative.starts_with(".cargo") {
                bytes = String::from_utf8(bytes).map(|t| packages(&t, &["env"])).unwrap_or_default().into_bytes();
            }
            put(&root.join(relative), &bytes)?;
            kept.insert(root.join(relative));
        }
        if project.kind == Kind::PlatformIo {
            self.libraries(folder, project, &mut kept)?;
        }
        prune(&root, &kept, true)?;
        masked.sort();
        Ok((Project { root, ..project.clone() }, masked))
    }
}

impl Stage {
    /// The libraries that PlatformIO downloaded for the project. They lie in a hidden
    /// folder, which the project's tree leaves out.
    fn libraries(&self, folder: &Folder, project: &Project, kept: &mut HashSet<PathBuf>) -> Result<()> {
        let mut total = 0;
        for relative in crate::libraries::downloaded(project) {
            let Ok(bytes) = folder.read(&relative, LARGEST_LIBRARY) else { continue };
            total += bytes.len() as u64;
            if total > MOST_LIBRARIES {
                bail!("The project's libraries hold more than {} MB, too much to copy for a simulation. Ask the user to simulate it in Solder.", MOST_LIBRARIES >> 20);
            }
            let to = self.code().join(relative);
            put(&to, &bytes)?;
            kept.insert(to);
        }
        Ok(())
    }
}

/// Keeps the time of unchanged files, so that only changes are compiled again.
pub fn put(path: &Path, bytes: &[u8]) -> Result<()> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap_or(path))?;
    Ok(fs::write(path, bytes)?)
}

fn prune(dir: &Path, kept: &HashSet<PathBuf>, top: bool) -> Result<()> {
    for e in fs::read_dir(dir)?.flatten() {
        let path = e.path();
        if !e.file_type()?.is_dir() {
            if !kept.contains(&path) {
                fs::remove_file(&path)?;
            }
        } else if !(top && e.file_name() == ".solder") {
            prune(&path, kept, false)?;
        }
    }
    Ok(())
}

/// A file or folder in a manifest that lies outside the manifest's own folder.
fn outside(v: &Value) -> Option<String> {
    let leaves = |p: &str| {
        let mut depth = 0;
        !Path::new(p).components().all(|c| {
            depth += match c { Component::Normal(_) => 1, Component::ParentDir => -1, Component::CurDir => 0, _ => i32::MIN / 2 };
            depth >= 0
        })
    };
    match v {
        Value::Table(t) => t.iter().find_map(|(k, v)| match v.as_str() {
            Some(p) if matches!(k.as_str(), "path" | "build") && leaves(p) => Some(p.to_string()),
            _ => outside(v),
        }),
        Value::Array(a) => a.iter().find_map(outside),
        _ => None,
    }
}

/// The part of Cargo's settings that says where packages come from. The rest
/// can name programs to start, or hold a token.
pub fn packages(config: &str, more: &[&str]) -> String {
    let mut t: Table = config.parse().unwrap_or_default();
    t.retain(|k, _| matches!(k, "source" | "registries") || more.contains(&k));
    for (_, r) in t.get_mut("registries").and_then(Value::as_table_mut).into_iter().flatten() {
        if let Some(r) = r.as_table_mut() {
            r.retain(|k, _| k == "index");
        }
    }
    toml::to_string(&t).unwrap_or_default()
}

/// A file with secrets, with every value replaced by one of the same length and
/// kind. Code keeps its names and shape, so that the program still compiles.
/// Comments go as well, since old passwords live there.
pub fn placeholders(bytes: &[u8], code: bool) -> Vec<u8> {
    let hidden = |b: u8| if b.is_ascii_whitespace() || b.is_ascii_punctuation() { b } else { b'x' };
    if !code {
        return bytes.iter().copied().map(hidden).collect();
    }
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    let find = |from: usize, what: &[u8]| bytes[from..].windows(what.len()).position(|w| w == what).map_or(bytes.len(), |n| from + n);
    let (mut out, mut i, mut bracket) = (Vec::with_capacity(bytes.len()), 0, false);
    while i < bytes.len() {
        let rest = &bytes[i..];
        let begins = i == 0 || !word(bytes[i - 1]);
        let raw = if begins { raw_string(rest) } else { None };
        if rest.starts_with(b"//") || rest.starts_with(b"/*") {
            let end = if rest[1] == b'/' { find(i, b"\n") } else { (find(i + 2, b"*/") + 2).min(bytes.len()) };
            out.extend(bytes[i..end].iter().map(|b| if *b == b'\n' { b'\n' } else { b' ' }));
            i = end;
        } else if let Some((open, close)) = raw {
            let end = find(i + open, &close);
            out.extend(&bytes[i..i + open]);
            out.extend(bytes[i + open..end].iter().map(|b| if *b == b'\n' { b'\n' } else { b'x' }));
            out.extend(&bytes[end..(end + close.len()).min(bytes.len())]);
            i = (end + close.len()).min(bytes.len());
        } else if rest[0] == b'"' || rest[0] == b'\'' && (rest.get(1) == Some(&b'\\') || rest.get(2) == Some(&b'\'')) {
            let quote = rest[0];
            // A file name in an #include is not a value.
            let line = out.rsplit(|b| *b == b'\n').next().unwrap_or_default();
            let include = quote == b'"' && String::from_utf8_lossy(line).replace(' ', "").trim() == "#include";
            out.push(quote);
            i += 1;
            while i < bytes.len() && bytes[i] != quote && (bytes[i] != b'\n' || quote == b'"') {
                if include || bytes[i] == b'\n' {
                    out.push(bytes[i]);
                } else if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    // An escape may stand for one character, and four letters after it are harmless.
                    i += 1;
                    out.push(b'x');
                    if bytes[i] == b'\n' {
                        out.pop();
                        out.extend(b"\\\n");
                    }
                } else {
                    out.push(b'x');
                }
                i += 1;
            }
            if i < bytes.len() {
                out.push(bytes[i]);
                i += 1;
            }
        } else if rest[0].is_ascii_digit() && begins {
            let end = rest.iter().position(|b| !word(*b) && *b != b'.' && *b != b'\'').unwrap_or(rest.len());
            // The length of an array is not a value.
            out.extend(if bracket { rest[..end].to_vec() } else { number(&rest[..end]) });
            i += end;
        } else {
            bracket = rest[0] == b'[' || bracket && rest[0].is_ascii_whitespace();
            out.push(rest[0]);
            i += 1;
        }
    }
    out
}

/// The length of the opening of `R"x(` or `r#"`, and what closes it.
fn raw_string(text: &[u8]) -> Option<(usize, Vec<u8>)> {
    let prefix = text.iter().take(4).position(|b| matches!(b, b'R' | b'r'))?;
    if !text[..prefix].iter().all(|b| matches!(b, b'u' | b'U' | b'L' | b'8' | b'b' | b'c')) {
        return None;
    }
    let rest = &text[prefix + 1..];
    if text[prefix] == b'R' {
        let open = rest.iter().take(20).position(|b| *b == b'(').filter(|_| rest[0] == b'"')?;
        return Some((prefix + 2 + open, [b")", &rest[1..open], b"\""].concat()));
    }
    let hashes = rest.iter().position(|b| *b != b'#')?;
    (rest[hashes] == b'"').then(|| (prefix + 2 + hashes, [&b"\""[..], &rest[..hashes]].concat()))
}

/// Another number that fits where this one did: a byte stays a byte.
fn number(text: &[u8]) -> Vec<u8> {
    if text.len() > 1 && text[0] == b'0' && text[1].is_ascii_alphanumeric() {
        let hex = text[1].eq_ignore_ascii_case(&b'x');
        let digit = |b: u8| if hex { b.is_ascii_hexdigit() } else { b.is_ascii_digit() };
        let from = if text[1].is_ascii_digit() { 1 } else { 2 };
        return text.iter().enumerate().map(|(i, b)| if i >= from && digit(*b) { b'1' } else { *b }).collect();
    }
    let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let mut out: Vec<u8> = if digits < 3 { vec![b'9'; digits] } else { (0..digits).map(|i| if i == 0 { b'1' } else { b'0' }).collect() };
    out.extend(text[digits..].iter().map(|b| if b.is_ascii_digit() { b'9' } else { *b }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_in_secret_files_become_placeholders_of_the_same_shape() {
        let code = |t: &str| String::from_utf8(placeholders(t.as_bytes(), true)).unwrap();
        assert_eq!(code("#include \"other.h\"\n#define PASS \"hun\\\"ter2\" // was hunter1\nconst char *ssid = \"Zuhause\";"),
            "#include \"other.h\"\n#define PASS \"xxxxxxxx\"               \nconst char *ssid = \"xxxxxxx\";");
        assert_eq!(code("uint8_t key[16] = {0x2B, 0xfe, 43, 7, 126};\nlong PIN2 = 482913UL;"), "uint8_t key[16] = {0x11, 0x11, 99, 9, 100};\nlong PIN2 = 100000UL;");
        assert_eq!(code("auto a = R\"y(ab\"cd)y\"; char b = 'q', c = '\\n';"), "auto a = R\"y(xxxxx)y\"; char b = 'x', c = 'x';");
        assert_eq!(code("const A: &str = r#\"p\"w\"#; fn f<'a>(x: &'a str) {}"), "const A: &str = r#\"xxx\"#; fn f<'a>(x: &'a str) {}");
        assert_eq!(code("/* hunter2 */ \"open hunter2"), "              \"xxxxxxxxxxxx");
        assert_eq!(placeholders("TOKEN=abc-1é\n".as_bytes(), false), "xxxxx=xxx-xxx\n".as_bytes());
    }

    #[test]
    fn only_the_places_of_packages_are_taken_from_cargos_settings() {
        let kept = packages("[registry]\ntoken = \"t\"\n[registries.own]\nindex = \"sparse+https://x/\"\ntoken = \"t\"\ncredential-provider = [\"sh\"]\n\
            [net]\ngit-fetch-with-cli = true\n[source.crates-io]\nreplace-with = \"own\"\n[env]\nA = \"1\"\n", &[]);
        assert!(kept.contains("sparse+https://x/") && kept.contains("replace-with"), "{kept}");
        assert!(!["token", "credential", "git-fetch", "env"].iter().any(|w| kept.contains(w)), "{kept}");
    }

    #[test]
    fn a_manifest_that_leads_outside_is_noticed() {
        let find = |t: &str| outside(&Value::Table(t.parse().unwrap()));
        assert_eq!(find("[dependencies]\na = { path = \"../a\" }"), Some("../a".into()));
        assert_eq!(find("[[bin]]\npath = \"/etc/x.rs\""), Some("/etc/x.rs".into()));
        assert_eq!(find("[dependencies]\na = { path = \"b/../a\" }"), None);
        // Reading such a script would never end.
        assert_eq!(find("[package]\nbuild = \"/dev/zero\""), Some("/dev/zero".into()));
        assert_eq!(find("[package]\nbuild = \"make/build.rs\""), None);
    }
}
