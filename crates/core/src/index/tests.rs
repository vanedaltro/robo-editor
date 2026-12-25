use super::*;
use std::time::Instant;

mod netlists;
mod verilogs;

/// An index of files that are not on the disk.
fn index(files: &[(&str, &str)]) -> Index {
    let mut index = Index { root: "/p".into(), ..Default::default() };
    for (name, text) in files {
        assert!(index.update(&Path::new("/p").join(name), text), "{name}");
    }
    index.read_outside();
    index
}

fn path(name: &str) -> PathBuf {
    Path::new("/p").join(name)
}

/// The place just after `needle`.
fn after(text: &str, needle: &str) -> Position {
    let i = text.find(needle).unwrap_or_else(|| panic!("no {needle}")) + needle.len();
    let (line, column) = LineIndex::new(text).position(i);
    Position { line, column }
}

/// Problems as `line: message`, counted from one.
fn problems(files: &[(&str, &str)]) -> Vec<String> {
    index(files).problems().into_iter().map(|d| format!("{}: {}", d.line + 1, d.message)).collect()
}

fn outline(name: &str, text: &str) -> Vec<String> {
    index(&[(name, text)]).outline(&path(name)).into_iter().map(|(depth, s)| format!("{}{} {}", "  ".repeat(depth), s.what.label(), s.name)).collect()
}

fn labels(files: &[(&str, &str)], needle: &str) -> Vec<String> {
    let (name, text) = files[0];
    index(files).completion(&path(name), after(text, needle)).into_iter().map(|c| c.label).collect()
}

fn hover(files: &[(&str, &str)], needle: &str) -> String {
    let (name, text) = files[0];
    index(files).hover(&path(name), after(text, needle)).map_or(String::new(), |h| h.text)
}

/// `file:line` of a definition, counted from one.
fn defined(files: &[(&str, &str)], needle: &str) -> String {
    let (name, text) = files[0];
    let found = index(files).definition(&path(name), after(text, needle));
    found.first().map_or(String::new(), |t| format!("{}:{}", t.path.strip_prefix("/p").unwrap_or(&t.path).display(), t.span.start.line + 1))
}

/// Reads every circuit file under the folder in SOLDER_CORPUS as one project, and
/// prints what it finds wrong and how long it takes. For real designs, in which
/// there should be next to nothing: SOLDER_CORPUS=~/designs cargo test -- --ignored corpus
#[test]
#[ignore = "needs a folder with designs"]
fn corpus() {
    let root = PathBuf::from(std::env::var_os("SOLDER_CORPUS").expect("SOLDER_CORPUS names no folder"));
    let project = Project { root: crate::disk::canonicalize(root).unwrap(), kind: crate::project::Kind::Rust, board: &crate::board::BOARDS[0], only: None };
    let mut index = Index::default();
    let start = Instant::now();
    index.refresh(&project, Vec::new());
    let (files, bytes) = (index.files.len(), index.files.values().map(|f| f.text.len()).sum::<usize>());
    let read = start.elapsed();
    let found = index.problems();
    println!("{files} files with {bytes} bytes in {read:?}, checked in {:?}", start.elapsed() - read);
    for d in &found {
        println!("{}:{}: {}", d.path.strip_prefix(&index.root).unwrap().display(), d.line + 1, d.message);
    }
    println!("{} problems, {} files unsure", found.len(), index.files.values().filter(|f| f.contents.unsure).count());
}
