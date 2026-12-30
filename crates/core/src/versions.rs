//! Earlier versions of a project, kept by git: what changed, keeping a version, going back.
//!
//! Only the project's own folder counts, also when it is part of a larger repository.
//! Nothing here runs before the user asks for it, since a repository's settings can name
//! programs that git starts.

use crate::toolchain;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// More than anybody scrolls through.
const MOST: &str = "300";
/// A longer comparison is of a recording or a listing.
const LONGEST: usize = 256 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    New,
    Changed,
    Deleted,
    /// Two versions were joined, and git could not decide between them.
    Conflict,
}

impl What {
    pub fn label(self) -> &'static str {
        match self {
            What::New => "new",
            What::Changed => "changed",
            What::Deleted => "deleted",
            What::Conflict => "conflict",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Within the project.
    pub path: PathBuf,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub id: String,
    pub author: String,
    /// Seconds since 1970.
    pub time: i64,
    pub about: String,
}

/// The git repository that a project is in.
#[derive(Clone, Debug)]
pub struct Versions {
    git: PathBuf,
    root: PathBuf,
}

/// Where git is. On a Mac without Apple's tools, `/usr/bin/git` only opens a dialog that
/// offers to install them, so it is not started then.
fn git() -> Result<PathBuf, String> {
    let found = toolchain::find(&["git"], &["/opt/homebrew/bin", "/usr/local/bin"]);
    let real = found.filter(|p| {
        !cfg!(target_os = "macos") || p != Path::new("/usr/bin/git") || toolchain::command("/usr/bin/xcode-select").arg("-p").output().is_ok_and(|o| o.status.success())
    });
    real.ok_or_else(|| "Keeping versions needs git. Install it from https://git-scm.com/downloads".into())
}

fn run(git: &Path, root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut c = toolchain::command(git);
    c.current_dir(root).stdin(Stdio::null()).env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0").env("LC_ALL", "C");
    // A variable from the terminal must not lead to another repository.
    for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        c.env_remove(v);
    }
    // File names are taken as they are, and a repository names no helper for looking at changes.
    c.args(["--literal-pathspecs", "-c", "core.fsmonitor=false", "-c", "core.quotepath=false"]).args(args);
    let out = c.output().map_err(|e| format!("Cannot start git: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = if said.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { said };
    Err(explain(said.trim()))
}

fn explain(said: &str) -> String {
    if said.contains("Please tell me who you are") || said.contains("unable to auto-detect email") || said.contains("empty ident name") {
        return "Git wants to know who keeps this version. Run once in a terminal:\ngit config --global user.name \"Your name\"\ngit config --global user.email \"you@example.com\"".into();
    }
    if said.contains("dubious ownership") {
        return "This folder belongs to another user of the computer, so git does not open it.".into();
    }
    said.trim_start_matches("fatal: ").trim_start_matches("error: ").to_string()
}

impl Versions {
    /// The repository of a project, or none if its versions are not kept yet.
    pub fn open(root: &Path) -> Result<Option<Self>, String> {
        let git = git()?;
        match run(&git, root, &["rev-parse", "--is-inside-work-tree"]) {
            Ok(said) if said.starts_with(b"true") => Ok(Some(Self { git, root: root.into() })),
            Ok(_) => Ok(None),
            Err(e) if e.contains("not a git repository") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Starts to keep versions of a project. The first one is up to the user.
    pub fn begin(root: &Path) -> Result<Self, String> {
        if let Some(v) = Self::open(root)? {
            return Ok(v);
        }
        let git = git()?;
        let ignore = root.join(".gitignore");
        if !ignore.exists() {
            std::fs::write(&ignore, ".solder/\n.pio/\nbuild/\ntarget/\n").map_err(|e| format!("Cannot write .gitignore: {e}"))?;
        }
        run(&git, root, &["init", "-q"])?;
        Ok(Self { git, root: root.into() })
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        run(&self.git, &self.root, args)
    }

    fn has_versions(&self) -> bool {
        self.run(&["rev-parse", "-q", "--verify", "HEAD"]).is_ok()
    }

    /// The project's folder within the repository, such as `robots/line/`, or nothing.
    fn prefix(&self) -> Result<String, String> {
        Ok(String::from_utf8_lossy(&self.run(&["rev-parse", "--show-prefix"])?).trim_end_matches(['\n', '\r']).to_string())
    }

    /// What is different from the last version, on disk.
    pub fn changes(&self) -> Result<Vec<Change>, String> {
        let prefix = self.prefix()?;
        let said = self.run(&["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--", "."])?;
        Ok(parse_status(&String::from_utf8_lossy(&said), &prefix))
    }

    /// The lines that changed in a file since the last version.
    pub fn difference(&self, change: &Change) -> Result<String, String> {
        let path = change.path.to_string_lossy();
        if change.what == What::New || !self.has_versions() {
            let bytes = std::fs::read(self.root.join(&change.path)).map_err(|e| e.to_string())?;
            if bytes.contains(&0) {
                return Ok("Not a text file.".into());
            }
            return Ok(shorten(String::from_utf8_lossy(&bytes).lines().map(|l| format!("+{l}\n")).collect()));
        }
        let said = self.run(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--no-renames", "HEAD", "--", &path])?;
        Ok(shorten(lines_only(&String::from_utf8_lossy(&said))))
    }

    /// Keeps these changes as a version. Others stay as they are.
    pub fn keep(&self, about: &str, changes: &[Change]) -> Result<(), String> {
        if about.trim().is_empty() {
            return Err("Say in a few words what changed.".into());
        }
        if changes.is_empty() {
            return Err("Nothing is chosen.".into());
        }
        if changes.iter().any(|c| c.what == What::Conflict) {
            return Err("Some files have a conflict. Solve it first, in a terminal or another git program.".into());
        }
        let paths: Vec<String> = changes.iter().map(|c| c.path.to_string_lossy().into_owned()).collect();
        // Long lists would not fit in a command on Windows.
        for some in paths.chunks(100) {
            self.run(&["add", "-A", "--"].into_iter().chain(some.iter().map(String::as_str)).collect::<Vec<_>>())?;
        }
        let all = self.changes()?.iter().all(|c| changes.iter().any(|d| d.path == c.path));
        let mut args = vec!["commit", "-q", "-m", about.trim(), "--"];
        if all {
            args.push(".");
        } else if paths.len() <= 100 {
            args.extend(paths.iter().map(String::as_str));
        } else {
            return Err("More than 100 files are chosen, but not all. Choose fewer, or all of them.".into());
        }
        self.run(&args).map(drop)
    }

    /// The versions that changed something in the project, newest first.
    pub fn list(&self) -> Result<Vec<Version>, String> {
        if !self.has_versions() {
            return Ok(Vec::new());
        }
        let said = self.run(&["log", "-n", MOST, "--no-show-signature", "--format=%H%x1f%an%x1f%at%x1f%s%x1e", "--", "."])?;
        Ok(String::from_utf8_lossy(&said).split('\x1e').filter_map(|v| {
            let mut f = v.trim_start().splitn(4, '\x1f');
            Some(Version { id: f.next().filter(|i| !i.is_empty())?.into(), author: f.next()?.into(), time: f.next()?.parse().ok()?, about: f.next()?.into() })
        }).collect())
    }

    /// What a version changed, all files in one text.
    pub fn about(&self, version: &Version) -> Result<String, String> {
        let said = self.run(&["show", "--no-ext-diff", "--no-textconv", "--no-color", "--no-renames", "--no-show-signature", "-m", "--first-parent", "--format=", "--relative", &version.id, "--", "."])?;
        Ok(shorten(files_and_lines(&String::from_utf8_lossy(&said))))
    }

    /// Makes the project's files as they were in a version. No version is lost: the files
    /// then count as changed, to be kept as a new version or not. Changes that no version
    /// has would be lost, so there must be none.
    pub fn go_back(&self, version: &Version) -> Result<(), String> {
        if !self.changes()?.is_empty() {
            return Err("Some changes are in no version yet, and would be lost. Keep them as a version first.".into());
        }
        let there = self.run(&["ls-tree", "-r", "--name-only", &version.id, "--", "."])?;
        if there.is_empty() {
            return Err("The project had no files in that version.".into());
        }
        self.run(&["restore", "--no-overlay", "--worktree", "--source", &version.id, "--", "."]).map(drop)
    }
}

fn parse_status(said: &str, prefix: &str) -> Vec<Change> {
    let changes = said.split('\0').filter_map(|entry| {
        let (state, path) = (entry.get(..2)?, entry.get(3..)?);
        let what = match state {
            "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" => What::Conflict,
            "??" => What::New,
            s if s.ends_with('D') || s == "D " => What::Deleted,
            s if s.starts_with('A') => What::New,
            _ => What::Changed,
        };
        Some(Change { path: path.strip_prefix(prefix).unwrap_or(path).into(), what })
    });
    let mut changes: Vec<_> = changes.collect();
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes
}

/// A comparison without git's own words at the top.
fn lines_only(diff: &str) -> String {
    match diff.find("\n@@") {
        Some(at) => diff[at + 1..].into(),
        None if diff.contains("Binary files") => "Not a text file.".into(),
        None => String::new(),
    }
}

/// The comparison of several files, each below its name.
fn files_and_lines(diff: &str) -> String {
    let mut out = String::new();
    for file in diff.split("\ndiff --git ").map(|f| f.strip_prefix("diff --git ").unwrap_or(f)).filter(|f| !f.is_empty()) {
        let head = file.find("\n@@").map_or(file, |at| &file[..at]);
        let named = |mark: &str, side: &str| head.lines().find_map(|l| l.strip_prefix(mark)?.trim_end_matches('\t').strip_prefix(side).map(String::from));
        let first = head.lines().next().unwrap_or_default();
        let name = named("+++ ", "b/").or_else(|| named("--- ", "a/")).unwrap_or_else(|| first.rsplit_once(" b/").map_or(first, |f| f.1).into());
        out += &format!("{name}\n{}\n", lines_only(file).trim_end());
    }
    out
}

fn shorten(mut text: String) -> String {
    if text.len() > LONGEST {
        let mut at = LONGEST;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        text.truncate(at);
        text += "\n… and more\n";
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A repository with a name for its author, whatever this computer has.
    fn repository(root: &Path) -> Versions {
        let v = Versions::begin(root).unwrap();
        for (key, value) in [("user.name", "Ada"), ("user.email", "ada@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false"), ("core.hooksPath", "none")] {
            v.run(&["config", key, value]).unwrap();
        }
        v
    }

    fn names(v: &Versions) -> Vec<(String, What)> {
        v.changes().unwrap().into_iter().map(|c| (c.path.to_string_lossy().replace('\\', "/"), c.what)).collect()
    }

    #[test]
    fn a_project_is_kept_changed_and_brought_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/main.cpp"), "int a = 1;\n").unwrap();
        fs::create_dir(root.join(".pio")).unwrap();
        fs::write(root.join(".pio/built"), "x").unwrap();
        assert!(Versions::open(root).unwrap().is_none());
        let v = repository(root);
        assert!(v.list().unwrap().is_empty());
        assert_eq!(names(&v), [(".gitignore".into(), What::New), ("src/main.cpp".into(), What::New)]);
        let all = v.changes().unwrap();
        assert_eq!(v.difference(&all[1]).unwrap(), "+int a = 1;\n");
        assert!(v.keep("  ", &all).is_err() && v.keep("Nothing", &[]).is_err());
        v.keep("It begins", &all).unwrap();
        assert!(v.changes().unwrap().is_empty());

        fs::write(root.join("src/main.cpp"), "int a = 2;\n").unwrap();
        fs::write(root.join("src/é [1].cpp"), "new\n").unwrap();
        let changes = v.changes().unwrap();
        assert_eq!(names(&v), [("src/main.cpp".into(), What::Changed), ("src/é [1].cpp".into(), What::New)]);
        assert_eq!(v.difference(&changes[0]).unwrap(), "@@ -1 +1 @@\n-int a = 1;\n+int a = 2;\n");
        // One of the two is kept, and the other stays a change.
        v.keep("Two", &changes[..1]).unwrap();
        assert_eq!(names(&v), [("src/é [1].cpp".into(), What::New)]);
        let first = v.list().unwrap().pop().unwrap();
        assert!(v.go_back(&first).unwrap_err().contains("in no version yet"));
        v.keep("A name with accents", &v.changes().unwrap()).unwrap();

        let list = v.list().unwrap();
        assert_eq!(list.iter().map(|v| v.about.as_str()).collect::<Vec<_>>(), ["A name with accents", "Two", "It begins"]);
        assert!(list[0].author == "Ada" && list[0].time > 1_700_000_000);
        assert_eq!(v.about(&list[1]).unwrap(), "src/main.cpp\n@@ -1 +1 @@\n-int a = 1;\n+int a = 2;\n");

        v.go_back(&first).unwrap();
        assert_eq!(fs::read_to_string(root.join("src/main.cpp")).unwrap(), "int a = 1;\n");
        assert_eq!(names(&v), [("src/main.cpp".into(), What::Changed), ("src/é [1].cpp".into(), What::Deleted)]);
        assert!(root.join(".pio/built").exists(), "what git ignores stays");
        assert_eq!(v.list().unwrap().len(), 3, "no version is lost");
        v.keep("As it was", &v.changes().unwrap()).unwrap();
        v.go_back(&v.list().unwrap()[1]).unwrap();
        assert_eq!(fs::read_to_string(root.join("src/é [1].cpp")).unwrap(), "new\n");
    }

    #[test]
    fn a_project_inside_a_larger_repository_leaves_the_rest_alone() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("robots/line");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("a.cpp"), "1\n").unwrap();
        fs::write(dir.path().join("other.txt"), "1\n").unwrap();
        let whole = repository(dir.path());
        whole.keep("All", &whole.changes().unwrap()).unwrap();
        fs::write(project.join("a.cpp"), "2\n").unwrap();
        fs::write(dir.path().join("other.txt"), "2\n").unwrap();
        let v = Versions::open(&project).unwrap().unwrap();
        assert_eq!(names(&v), [("a.cpp".into(), What::Changed)]);
        v.keep("Line", &v.changes().unwrap()).unwrap();
        assert_eq!(names(&whole), [("other.txt".into(), What::Changed)]);
        assert_eq!(v.about(&v.list().unwrap()[0]).unwrap(), "a.cpp\n@@ -1 +1 @@\n-1\n+2\n");
        v.go_back(&v.list().unwrap()[1]).unwrap();
        assert_eq!(fs::read_to_string(project.join("a.cpp")).unwrap(), "1\n");
        assert_eq!(fs::read_to_string(dir.path().join("other.txt")).unwrap(), "2\n");
    }

    #[test]
    fn what_git_says_is_read() {
        let c = |path: &str, what| Change { path: path.into(), what };
        let said = "?? p/new.cpp\0 M p/a b.cpp\0D  p/gone\0AM p/added\0UU p/both\0";
        assert_eq!(parse_status(said, "p/"), [c("a b.cpp", What::Changed), c("added", What::New), c("both", What::Conflict), c("gone", What::Deleted), c("new.cpp", What::New)]);
        assert!(explain("Author identity unknown\n\n*** Please tell me who you are.").contains("user.name"));
    }
}
