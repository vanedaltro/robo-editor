//! The documents and the project page say what the program does. These tests fail when one of
//! them was left behind, so that a change of the program comes with its words.

use solder_core::agent::TOOLS;
use solder_core::board::BOARDS;
use solder_core::project::Template;
use solder_core::robot::{CHOICES, FIELDS};
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn text(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}")).replace("\r\n", "\n")
}
fn solder(dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_solder-cli")).args(args).current_dir(dir).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}
fn markdown() -> Vec<String> {
    let docs = std::fs::read_dir(root().join("docs")).unwrap().map(|f| format!("docs/{}", f.unwrap().file_name().to_string_lossy()));
    docs.filter(|f| f.ends_with(".md")).chain(["README.md".into(), "ROADMAP.md".into(), "packaging/notes.md".into()]).collect()
}

#[test]
fn every_command_is_in_the_guide() {
    let help = solder(&root(), &["--help"]).1.replace("\r\n", "\n");
    let list = help.split("Commands:\n").nth(1).unwrap().split("\n\n").next().unwrap();
    let guide = text("docs/guide.md") + &text("docs/schematic-api.md");
    let missing: Vec<&str> = list.lines().filter_map(|l| l.split_whitespace().next()).filter(|c| *c != "help" && !guide.contains(&format!("solder-cli {c}"))).collect();
    assert!(missing.is_empty(), "docs/guide.md does not mention: {missing:?}");
}

#[test]
fn boards_tools_and_choices_are_named() {
    // Two boards may share the start of their name, as "Arduino Uno, Nano" does.
    let short = |n: &str| n.split(" (").next().unwrap().trim_start_matches("Arduino ").trim_start_matches("Seeed ").to_string();
    let (readme, page) = (text("README.md"), text("site/index.html"));
    for b in BOARDS {
        let name = short(b.name);
        assert!(readme.contains(&name), "README.md does not name the board {name}");
        let brief = name.trim_start_matches("ESP32 ").trim_start_matches("ESP32-").to_string();
        assert!(page.contains(&brief), "site/index.html does not name the board {brief}");
    }
    // One of them builds, and the guide counts it apart.
    let count = format!("with {} tools", TOOLS.len() - 1);
    assert!(text("docs/guide.md").contains(&count), "docs/guide.md should say \"{count}\"");
    let robot = text("docs/robot.md").to_lowercase();
    for word in ["length", "width", "battery", "encoders", "distance sensor", "servo", "line sensors", "bumpers", "motion sensor", "stall current", "diameter"] {
        assert!(robot.contains(word), "docs/robot.md does not mention: {word}");
    }
    assert_eq!((FIELDS.len(), CHOICES.len(), Template::ALL.len()), (7, 6, 11), "Something is new. Describe it in docs/robot.md, docs/guide.md and on the page, then change these numbers.");
}

#[test]
fn the_release_notes_are_for_this_version() {
    let version = env!("CARGO_PKG_VERSION");
    assert!(text("packaging/notes.md").contains(&format!("**New in {version}**")), "packaging/notes.md is not about {version}");
    assert!(text("Cargo.toml").contains(&format!("\nversion = \"{version}\"")), "The two Cargo.toml have different versions");
}

/// The name that GitHub gives a heading.
fn anchor(heading: &str) -> String {
    let words = heading.trim_start_matches('#').trim().to_lowercase();
    words.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).map(|c| if c == ' ' { '-' } else { c }).collect()
}
fn anchors(markdown: &str) -> Vec<String> {
    let mut code = false;
    markdown.lines().filter(|l| { code ^= l.starts_with("```"); !code && l.starts_with('#') }).map(anchor).collect()
}

#[test]
fn links_lead_somewhere() {
    let ours = "https://github.com/vanedaltro/robo-editor/blob/main/";
    let mut wrong = Vec::new();
    let mut check = |from: &str, link: &str, base: &Path| {
        let (file, place) = link.split_once('#').unwrap_or((link, ""));
        let to = if file.is_empty() { root().join(from) } else { base.join(file) };
        // The demo is built when the page is published.
        if file == "demo/" { return }
        let to = if to.is_dir() && from.ends_with(".html") { to.join("index.html") } else { to };
        if !to.exists() {
            wrong.push(format!("{from}: {link}"));
        } else if !place.is_empty() && to.extension().is_some_and(|e| e == "md" || e == "html") {
            let there = std::fs::read_to_string(&to).unwrap().replace("\r\n", "\n");
            let found = if to.extension().is_some_and(|e| e == "md") { anchors(&there).iter().any(|a| a == place) } else { there.contains(&format!("id=\"{place}\"")) };
            if !found {
                wrong.push(format!("{from}: {link} has no such place"));
            }
        }
    };
    for f in markdown() {
        let page = text(&f);
        let base = root().join(&f).parent().unwrap().to_path_buf();
        for link in page.split("](").skip(1).filter_map(|l| l.split(')').next()).chain(page.split("href=\"").skip(1).filter_map(|l| l.split('"').next())) {
            match link.strip_prefix(ours) {
                Some(l) => check(&f, l, &root()),
                None if link.contains("://") || link.contains(' ') || link.is_empty() => {}
                None => check(&f, link, &base),
            }
        }
    }
    for f in ["site/index.html", "site/robot-builder.html"] {
        let page = text(f);
        let links = ["href=\"", "src=\""].iter().flat_map(|a| page.split(a).skip(1)).filter_map(|l| l.split('"').next());
        for link in links {
            match link.strip_prefix(ours) {
                Some(l) => check(f, l, &root()),
                None if link.contains("://") => {}
                // Made by site/i18n/build.py.
                None if ["fr/", "pt-br/", "es/"].iter().any(|l| link.starts_with(l)) => {}
                None => check(f, link, &root().join("site")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What stands in `<code id="...">`.
fn code(page: &str, id: &str) -> String {
    let inside = page.split(&format!("<code id=\"{id}\">")).nth(1).unwrap().split("</code>").next().unwrap();
    inside.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

#[test]
fn the_programs_of_the_robot_tutorial_drive() {
    let page = text("site/robot-builder.html");
    let (program, bumpers) = (code(&page, "program"), code(&page, "bumpers"));
    let guide = text("docs/robot.md");
    let short = guide.split("```cpp\n").nth(1).unwrap().split("```").next().unwrap().to_string();
    let start = "void loop() {\n";
    assert!(program.contains(start));
    let longer = program.replacen(start, &format!("{start}{bumpers}\n"), 1);
    let dir = tempfile::tempdir().unwrap();
    std::thread::scope(|s| {
        for (name, board, first, then) in [("a", "esp32-devkit-v1", &program, &longer), ("b", "arduino-uno", &program, &longer), ("c", "arduino-uno", &short, &short)] {
            let dir = dir.path();
            s.spawn(move || {
                let ok = |args: &[&str]| {
                    let (ok, said) = solder(dir, args);
                    assert!(ok, "{args:?}: {said}");
                    said
                };
                ok(&["new", name, "--template", "robot", "--board", board]);
                ok(&["robot", name, "wheels=4", "looks=yes"]);
                let main = dir.join(name).join("src/main.cpp");
                std::fs::write(&main, first).unwrap();
                ok(&["check", name]);
                assert!(ok(&["test", name]).contains("The test passed"));
                // The next step of the tutorial leaves the program alone.
                ok(&["robot", name, "bumpers=yes"]);
                assert_eq!(&std::fs::read_to_string(&main).unwrap(), first);
                std::fs::write(&main, then).unwrap();
                ok(&["check", name]);
                assert!(ok(&["test", name]).contains("The test passed"));
            });
        }
    });
}
