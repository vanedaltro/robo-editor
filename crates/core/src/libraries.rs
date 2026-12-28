//! Real Arduino libraries for the simulator: finds those that a sketch includes, on
//! this computer, and compiles their own source against Solder's Arduino core.
//!
//! Nothing is downloaded here. PlatformIO and the Arduino IDE put libraries in their
//! places, and this only looks there.

mod include;

use crate::project::{Kind, Project};
use crate::toolchain::Step;
use anyhow::{Result, bail};
use include::Include;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Component, Path, PathBuf};

/// Where compiled libraries are kept, inside the project.
pub const OBJECTS: &str = ".solder/sim/lib";
/// Solder's own versions of some libraries, for when the real one is not there.
pub const STAND_INS: &str = "libraries/";
const HEADERS: &[&str] = &["h", "hpp", "hh", "hxx", "inc", "ipp", "tpp", "def"];
const SOURCES: &[&str] = &["c", "cpp", "cc", "cxx"];
/// Folders that are not part of a library.
const APART: &[&str] = &["example", "examples", "test", "tests", "extras", "docs", "doc"];
/// Longer files hold pictures or fonts, with the includes at the top.
const SCANNED: usize = 1 << 20;

/// What the compile command gets from here.
#[derive(Default)]
pub struct Found {
    /// Compile what is not compiled yet, in any order.
    pub steps: Vec<Step>,
    pub objects: Vec<String>,
    /// Where the sketch finds the headers.
    pub includes: Vec<String>,
    pub notes: Vec<String>,
}

struct Library {
    name: String,
    /// Made for this chip, as far as the library says.
    fits: bool,
    /// Holds compiled code for the chip only.
    precompiled: bool,
    dir: PathBuf,
    includes: Vec<PathBuf>,
    sources: Vec<PathBuf>,
    defines: Vec<String>,
}

fn extension(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// All files below a folder, without hidden ones and those that are not part of a library.
fn files(dir: &Path, deep: bool, out: &mut Vec<PathBuf>, depth: usize) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if name.starts_with('.') || out.len() > 20_000 {
            continue;
        }
        if !p.is_dir() {
            out.push(p);
        } else if deep && depth < 12 && !APART.contains(&name.as_str()) {
            files(&p, true, out, depth + 1);
        }
    }
}

fn list(dir: &Path, deep: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    files(dir, deep, &mut out, 0);
    out
}

fn property<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == name)).map(|(_, v)| v.trim())
}

/// PlatformIO's patterns for files, where `*` stops at a folder and `**` does not.
/// A pattern that fits a folder means everything in it.
fn matches(pattern: &str, path: &str) -> bool {
    fn fits(p: &[u8], t: &[u8]) -> bool {
        match (p, t) {
            ([], _) => t.is_empty() || t[0] == b'/',
            ([b'*', b'*', b'/', rest @ ..], _) => fits(rest, t) || t.iter().position(|c| *c == b'/').is_some_and(|i| fits(p, &t[i + 1..])),
            ([b'*', b'*'], _) => true,
            ([b'*', rest @ ..], _) => (0..=t.iter().position(|c| *c == b'/').unwrap_or(t.len())).any(|i| fits(rest, &t[i..])),
            ([b'?', rest @ ..], [_, t @ ..]) => fits(rest, t),
            ([a, rest @ ..], [b, t @ ..]) => a == b && fits(rest, t),
            _ => false,
        }
    }
    fits(pattern.trim_start_matches("./").trim_end_matches('/').as_bytes(), path.as_bytes())
}

/// `+<*> -<examples/>`: the last pattern that fits decides.
fn wanted(filter: &str, path: &str) -> bool {
    let mut yes = false;
    for rule in filter.split(['+', '-']).zip(std::iter::once('+').chain(filter.chars().filter(|c| matches!(c, '+' | '-')))) {
        let (text, sign) = rule;
        if let Some(pattern) = text.trim().strip_prefix('<').and_then(|t| t.strip_suffix('>'))
            && matches(pattern, path)
        {
            yes = sign == '+';
        }
    }
    yes
}

impl Library {
    fn open(dir: &Path) -> Self {
        let text = |name: &str| fs::read_to_string(dir.join(name)).ok();
        let properties = text("library.properties");
        let json: serde_json::Value = text("library.json").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let build = &json["build"];
        // A folder of the library, never one outside.
        let inner = |v: &serde_json::Value| v.as_str().map(|s| dir.join(s)).filter(|p| within(p, dir) && p.is_dir());
        let words = |v: &serde_json::Value| -> Vec<String> {
            let of = |s: &str| s.split([' ', ',']).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
            v.as_str().map(of).or_else(|| Some(v.as_array()?.iter().filter_map(|x| x.as_str()).flat_map(of).collect())).unwrap_or_default()
        };
        let src = dir.join("src");
        let (mut includes, mut sources);
        if inner(&build["srcDir"]).is_some() || !build["srcFilter"].is_null() || !build["includeDir"].is_null() || properties.is_none() {
            let root = inner(&build["srcDir"]).unwrap_or_else(|| if src.is_dir() { src.clone() } else { dir.to_path_buf() });
            sources = list(&root, true);
            let filter = words(&build["srcFilter"]).join(" ");
            if !filter.is_empty() {
                sources.retain(|p| p.strip_prefix(&root).is_ok_and(|r| wanted(&filter, &r.to_string_lossy().replace('\\', "/"))));
            }
            includes = vec![root];
            includes.extend(inner(&build["includeDir"]).or_else(|| Some(dir.join("include")).filter(|d| d.is_dir())));
        } else if src.is_dir() {
            sources = list(&src, true);
            includes = vec![src];
        } else {
            sources = list(dir, false);
            sources.extend(list(&dir.join("utility"), false));
            includes = vec![dir.to_path_buf()];
            includes.extend(Some(dir.join("utility")).filter(|d| d.is_dir()));
        }
        sources.retain(|p| SOURCES.contains(&extension(p).as_str()));
        let property = |name| properties.as_deref().and_then(|t| property(t, name));
        let chips = property("architectures").map_or_else(|| words(&json["platforms"]), |a| a.split(',').map(|s| s.trim().to_string()).collect());
        let mut flags = words(&build["flags"]).into_iter();
        let mut defines = Vec::new();
        while let Some(f) = flags.next() {
            // Nothing but names and values: other options could make the compiler do anything.
            match f.strip_prefix("-D") {
                Some("") => defines.extend(flags.next().map(|n| format!("-D{n}"))),
                Some(_) => defines.push(f),
                None => {}
            }
        }
        Self {
            name: property("name").or(json["name"].as_str()).map(String::from)
                .unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned()),
            fits: chips.is_empty() || chips.iter().any(|c| matches!(c.as_str(), "*" | "esp32" | "espressif32")),
            precompiled: property("precompiled").is_some_and(|p| p != "false"),
            dir: dir.to_path_buf(),
            includes, sources, defines,
        }
    }

    fn header(&self, name: &str) -> Option<PathBuf> {
        self.includes.iter().map(|d| d.join(name)).find(|p| within(p, &self.dir) && p.is_file())
    }
}

/// Without `..` that lead out of the folder. Links do count as part of it.
fn within(path: &Path, dir: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(dir) else { return false };
    let mut depth = 0;
    rest.components().all(|c| {
        depth += match c { Component::Normal(_) => 1, Component::ParentDir => -1, Component::CurDir => 0, _ => i32::MIN / 2 };
        depth >= 0
    })
}

/// `name = value` lines of a section, with the lines that continue a value.
fn section(ini: &str, name: &str) -> BTreeMap<String, Vec<String>> {
    let (mut out, mut inside, mut last): (BTreeMap<String, Vec<String>>, bool, _) = (BTreeMap::new(), false, String::new());
    for line in ini.lines() {
        let text = line.split(" ;").next().unwrap_or("").trim();
        if text.is_empty() || text.starts_with([';', '#']) {
            continue;
        }
        if let Some(s) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            inside = s == name;
        } else if inside && line.starts_with([' ', '\t']) {
            out.entry(last.clone()).or_default().push(text.into());
        } else if inside && let Some((k, v)) = text.split_once('=') {
            last = k.trim().to_string();
            out.insert(last.clone(), Some(v.trim()).filter(|v| !v.is_empty()).into_iter().map(String::from).collect());
        }
    }
    out
}

/// Where PlatformIO puts the downloaded libraries of an environment.
fn libdeps(project: &Project, env: &str) -> Option<PathBuf> {
    (!env.is_empty()).then(|| project.root.join(".pio/libdeps").join(env))
}

/// The environment that PlatformIO builds, and the libraries that it is to have.
fn environment(ini: &str) -> (String, Vec<String>) {
    let main = section(ini, "platformio");
    let chosen = main.get("default_envs").and_then(|v| v.first()).and_then(|v| v.split(',').next()).map(|v| v.trim().to_string());
    let first = || ini.lines().find_map(|l| l.trim().strip_prefix("[env:")?.strip_suffix(']')).map(String::from);
    // It becomes the name of a folder, and must not lead anywhere else.
    let env = chosen.or_else(first).filter(|e| !e.contains(['/', '\\', ':']) && !e.starts_with('.')).unwrap_or_default();
    let mut names = Vec::new();
    for part in ["env".to_string(), format!("env:{env}")] {
        let deps = section(ini, &part).remove("lib_deps").unwrap_or_default();
        names.extend(deps.iter().flat_map(|l| l.split(", ")).map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with("${")));
    }
    names.dedup();
    (env, names)
}

/// `adafruit/Adafruit SSD1306@^2.5` and `https://…/PID.git#v2` by their plain names.
fn plain(dependency: &str) -> String {
    let text = dependency.split_once(" @").map_or(dependency, |d| d.0);
    let text = text.rsplit('/').next().unwrap_or(text);
    text.split(['@', '#']).next().unwrap_or(text).trim_end_matches(".git").trim().to_string()
}

fn letters(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The folder of the Arduino IDE and arduino-cli for the user's own libraries.
#[cfg_attr(test, allow(dead_code))]
fn arduino_folder() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("ARDUINO_DIRECTORIES_USER").filter(|d| !d.is_empty()) {
        return Some(d.into());
    }
    let home = std::env::home_dir()?;
    let settings = [home.join(".arduinoIDE"), home.join("Library/Arduino15"), home.join(".arduino15"), home.join("AppData/Local/Arduino15")];
    let named = settings.iter().find_map(|d| {
        let text = fs::read_to_string(d.join("arduino-cli.yaml")).ok()?;
        let user = text.lines().skip_while(|l| !l.starts_with("directories:")).skip(1).take_while(|l| l.starts_with(' ')).find_map(|l| l.trim().strip_prefix("user:"))?;
        Some(PathBuf::from(user.trim().trim_matches(['"', '\'']))).filter(|p| p.is_absolute())
    });
    named.or_else(|| Some(home.join(if cfg!(any(target_os = "macos", windows)) { "Documents/Arduino" } else { "Arduino" })))
}

/// Libraries that the user put there or had downloaded, the project's own first.
fn installed(project: &Project, env: &str, user: Option<&Path>) -> Vec<Library> {
    let places = match project.kind {
        Kind::PlatformIo => std::iter::once(project.root.join("lib")).chain(libdeps(project, env)).collect::<Vec<_>>(),
        _ => user.map(|u| u.join("libraries")).into_iter().collect(),
    };
    let dirs = places.iter().flat_map(|p| {
        let mut dirs: Vec<PathBuf> = fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.retain(|d| !d.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')));
        dirs.sort();
        dirs
    });
    dirs.map(|d| Library::open(&d)).collect()
}

/// Where the headers of all libraries lie that the project may use, for the editor.
pub fn folders(project: &Project) -> Vec<PathBuf> {
    let ini = fs::read_to_string(project.root.join("platformio.ini")).unwrap_or_default();
    installed(project, &environment(&ini).0, user_folder().as_deref()).into_iter().flat_map(|l| l.includes).collect()
}

/// The files of the libraries that PlatformIO downloaded, relative to the project.
pub fn downloaded(project: &Project) -> Vec<PathBuf> {
    let ini = fs::read_to_string(project.root.join("platformio.ini")).unwrap_or_default();
    let Some(place) = libdeps(project, &environment(&ini).0) else { return Vec::new() };
    let useful = |p: &PathBuf| {
        let e = extension(p);
        within(p, &project.root) && (HEADERS.contains(&e.as_str()) || SOURCES.contains(&e.as_str()) || p.ends_with("library.json") || p.ends_with("library.properties"))
    };
    list(&place, true).into_iter().filter(useful).filter_map(|p| Some(p.strip_prefix(&project.root).ok()?.to_path_buf())).collect()
}

fn user_folder() -> Option<PathBuf> {
    #[cfg(test)]
    return tests::USER.with(|u| u.borrow().clone());
    #[cfg(not(test))]
    arduino_folder()
}

/// Headers of the ESP32's core that Solder does not have, to tell them from missing libraries.
const OF_THE_CORE: &[&str] = &["FS.h", "SD.h", "SD_MMC.h", "SPIFFS.h", "LittleFS.h", "FFat.h", "BluetoothSerial.h", "HTTPClient.h", "HTTPUpdate.h", "WiFiClient.h",
    "WiFiClientSecure.h", "NetworkClient.h", "WiFiUdp.h", "WiFiMulti.h", "WiFiServer.h", "Update.h", "ArduinoOTA.h", "ESPmDNS.h", "DNSServer.h", "Client.h", "Server.h", "Udp.h",
    "IPAddress.h", "USB.h", "ESP_I2S.h", "I2S.h", "Ethernet.h", "ETH.h"];
const OF_THE_CORE_BEGIN: &[&str] = &["avr/", "util/", "BLE", "USBHID", "driver/", "esp_", "esp32", "soc/", "hal/", "rom/", "nvs", "lwip/", "mbedtls/", "esp32/"];

fn standard(name: &str) -> bool {
    const C: &[&str] = &["assert.h", "ctype.h", "errno.h", "fenv.h", "float.h", "inttypes.h", "iso646.h", "limits.h", "locale.h", "malloc.h", "math.h",
        "setjmp.h", "signal.h", "stdarg.h", "stdatomic.h", "stdbool.h", "stddef.h", "stdint.h", "stdio.h", "stdlib.h", "string.h", "strings.h", "time.h", "unistd.h", "wchar.h"];
    !name.contains('.') || C.contains(&name) || name.starts_with("sys/")
}

fn text(path: &Path) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    let _ = fs::File::open(path).and_then(|f| f.take(SCANNED as u64).read_to_end(&mut bytes));
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Everything that the sketch leads to.
#[derive(Default)]
struct Graph {
    /// Which libraries each one includes.
    uses: BTreeMap<usize, BTreeSet<usize>>,
    /// Those that include a file of the project itself.
    settings: BTreeSet<usize>,
    /// Files that a library includes, whatever their names end in.
    reached: BTreeMap<usize, BTreeSet<PathBuf>>,
    stand_ins: BTreeSet<&'static str>,
    /// Headers that nobody has, and the library that asks, or none for the sketch.
    missing: BTreeSet<(Option<usize>, String)>,
}

struct Search<'a> {
    root: &'a Path,
    /// Where the project keeps its own headers.
    own: Vec<PathBuf>,
    all: &'a [Library],
    core: &'a [(&'static str, &'static str)],
    names: HashSet<&'a str>,
}

impl Search<'_> {
    fn stand_in(&self, name: &str) -> Option<&(&'static str, &'static str)> {
        self.core.iter().find(|f| f.0.strip_prefix(STAND_INS) == Some(name))
    }

    /// Follows the includes. `banned` libraries are as if they were not there.
    fn run(&self, sketch: &[(PathBuf, String)], banned: &BTreeSet<usize>) -> Graph {
        let mut g = Graph::default();
        // Whose file it is, its folder, and its text or where to read it.
        type Task<'t> = (Option<usize>, PathBuf, Option<&'t str>);
        let mut todo: VecDeque<Task> = sketch.iter().map(|(p, t)| (None, self.root.join(p), Some(t.as_str()))).collect();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut cached: HashMap<String, Option<(usize, PathBuf)>> = HashMap::new();
        while let Some((owner, path, given)) = todo.pop_front() {
            if !seen.insert(path.clone()) {
                continue;
            }
            let read;
            let given = match given {
                Some(t) => t,
                None => {
                    read = text(&path);
                    &read
                }
            };
            for Include { name, quoted, sure } in include::scan(given) {
                let near = path.parent().map(|d| d.join(&name)).filter(|p| quoted && p.is_file());
                let home = owner.map_or(self.root, |i| &self.all[i].dir);
                if let Some(p) = near.filter(|p| within(p, home)) {
                    if let Some(i) = owner {
                        g.reached.entry(i).or_default().insert(p.clone());
                    }
                    todo.push_back((owner, p, None));
                    continue;
                }
                if self.names.contains(name.as_str()) || standard(&name) {
                    continue;
                }
                if let Some(p) = owner.and_then(|i| self.all[i].header(&name)) {
                    todo.push_back((owner, p, None));
                    continue;
                }
                if let Some(p) = self.own.iter().map(|d| d.join(&name)).find(|p| within(p, self.root) && p.is_file()) {
                    if let Some(i) = owner {
                        g.settings.insert(i);
                    }
                    todo.push_back((None, p, None));
                    continue;
                }
                let found = cached.entry(name.clone()).or_insert_with(|| {
                    let have = self.all.iter().enumerate().filter(|(i, _)| !banned.contains(i)).filter_map(|(i, l)| Some((i, l.header(&name)?)));
                    // Of several, the one named like the header, as the Arduino IDE does.
                    let stem = letters(name.split('.').next().unwrap_or(""));
                    have.min_by_key(|(i, _)| (!self.all[*i].fits, letters(&self.all[*i].name) != stem, *i))
                });
                if let Some((i, p)) = found.clone() {
                    if owner.is_none_or(|o| o != i) && let Some(o) = owner {
                        g.uses.entry(o).or_default().insert(i);
                    }
                    if !g.uses.contains_key(&i) || !seen.contains(&p) {
                        g.uses.entry(i).or_default();
                        todo.push_back((Some(i), p, None));
                        todo.extend(self.all[i].sources.iter().map(|s| (Some(i), s.clone(), None)));
                    }
                } else if let Some((file, inner)) = self.stand_in(&name) {
                    if g.stand_ins.insert(file) {
                        todo.push_back((None, self.root.join(".solder/sim").join(file), Some(inner)));
                    }
                } else if sure {
                    g.missing.insert((owner, name));
                }
            }
        }
        g
    }
}

fn mix(text: &(impl Hash + ?Sized)) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// `flags` are those of the sketch's own compile command, without folders. With
/// `outside`, libraries may lie outside of the project.
pub fn find(project: &Project, sketch: &[(PathBuf, String)], compiler: &Path, flags: &[String], core: &[(&'static str, &'static str)], outside: bool) -> Result<Found> {
    let user = user_folder();
    let ini = if project.kind == Kind::PlatformIo { fs::read_to_string(project.root.join("platformio.ini")).unwrap_or_default() } else { String::new() };
    let (env, named) = environment(&ini);
    let all = installed(project, &env, user.as_deref().filter(|_| outside));
    let own: Vec<PathBuf> = ["include", "src"].iter().map(|d| project.root.join(d)).filter(|d| d.is_dir()).collect();
    let search = Search { root: &project.root, own, all: &all, core, names: core.iter().map(|f| f.0).collect() };
    let mut banned = BTreeSet::new();
    let mut out = Found::default();
    let graph = loop {
        let g = search.run(sketch, &banned);
        // A library that lacks something cannot be compiled. Solder's version still works.
        let broken = g.missing.iter().find_map(|(owner, name)| {
            let i = (*owner)?;
            core.iter().filter_map(|f| f.0.strip_prefix(STAND_INS)).any(|h| all[i].header(h).is_some()).then_some((i, name.clone()))
        });
        let Some((i, name)) = broken else { break g };
        out.notes.push(format!("Your copy of {} needs {name}, which is not there, so Solder uses its own version.", all[i].name));
        banned.insert(i);
    };

    let absent: Vec<String> = named.iter().map(|n| plain(n))
        .filter(|n| !all.iter().any(|l| [Some(l.name.as_str()), l.dir.file_name().and_then(|f| f.to_str())].iter().flatten().any(|x| letters(x) == letters(n)))).collect();
    // Only what the sketch itself asks for. Libraries have files for other chips too, and
    // what those include does not matter.
    let missing: Vec<&str> = graph.missing.iter().filter(|m| m.0.is_none()).map(|m| m.1.as_str()).collect();
    let of_the_core = |n: &str| OF_THE_CORE.contains(&n) || OF_THE_CORE_BEGIN.iter().any(|b| n.starts_with(b));
    let lost: Vec<&str> = missing.iter().copied().filter(|n| !of_the_core(n)).collect();
    if !lost.is_empty() && !absent.is_empty() {
        let missing_tool = crate::toolchain::platformio().err().map(|m| format!(" {} is not installed. {}.", m.tool, m.install)).unwrap_or_default();
        bail!("the project needs {}, and platformio.ini names libraries that are not downloaded yet: {}. Press Build once, and PlatformIO downloads them. Or run in the project's folder: pio pkg install.{missing_tool}",
            lost.join(", "), absent.join(", "));
    }
    for name in &missing {
        out.notes.push(if of_the_core(name) {
            format!("{name} belongs to the {}'s own libraries, and Solder does not simulate it.", project.board.brain())
        } else if project.kind != Kind::PlatformIo && !outside {
            format!("No library in the project has {name}. Assistants cannot use the Arduino libraries folder, so the user has to simulate this sketch in Solder.")
        } else if project.kind == Kind::PlatformIo {
            format!("No library has {name}. Add the library to lib_deps in platformio.ini, or put it in the lib folder.")
        } else {
            format!("No library has {name}. Install it with the Arduino IDE's Library Manager{}.",
                user.as_ref().map(|u| format!(", or put it in {}", u.join("libraries").display())).unwrap_or_default())
        });
    }

    // A path from where the compiler runs, if there is one.
    let shown = |p: &Path| p.strip_prefix(&project.root).unwrap_or(p).to_string_lossy().into_owned();
    let folders = |set: &BTreeSet<usize>| -> Vec<String> {
        set.iter().flat_map(|i| all[*i].includes.iter().map(|d| {
            // On a computer that ignores capitals, Time.h would take the place of time.h.
            let clash = fs::read_dir(d).into_iter().flatten().flatten().any(|e| {
                let name = e.file_name().to_string_lossy().to_lowercase();
                name.ends_with(".h") && standard(&name)
            });
            [if clash { "-idirafter" } else { "-isystem" }.to_string(), shown(d)]
        })).flatten().collect()
    };
    let used: BTreeSet<usize> = graph.uses.keys().copied().collect();
    out.includes = folders(&used);
    out.includes.extend(["-idirafter".to_string(), format!(".solder/sim/{}", STAND_INS.trim_end_matches('/'))]);
    let mut known: HashMap<usize, u64> = HashMap::new();
    let mut headers = |i: usize| *known.entry(i).or_insert_with(|| {
        let mut paths: Vec<PathBuf> = all[i].includes.iter().flat_map(|d| list(d, true)).filter(|p| HEADERS.contains(&extension(p).as_str())).collect();
        paths.extend(graph.reached.get(&i).into_iter().flatten().cloned());
        paths.sort();
        paths.dedup();
        mix(&paths.iter().map(|p| (shown(p), mix(&fs::read(p).unwrap_or_default()))).collect::<Vec<_>>())
    });
    let tool = fs::metadata(compiler).map(|m| (m.len(), m.modified().ok())).ok();
    let common = mix(&(compiler, tool, core, env!("CARGO_PKG_VERSION")));
    let objects = project.root.join(OBJECTS);
    fs::create_dir_all(&objects)?;
    let mut kept = HashSet::new();
    for &i in &used {
        let l = &all[i];
        if l.precompiled {
            bail!("{} comes as finished code for the chip, which cannot run on this computer. Try it on a real board.", l.name);
        }
        // Itself and all that it leads to.
        let mut reach = BTreeSet::from([i]);
        let mut next = vec![i];
        while let Some(n) = next.pop() {
            next.extend(graph.uses.get(&n).into_iter().flatten().filter(|m| reach.insert(**m)));
        }
        let mut args: Vec<String> = flags.iter().filter(|f| !f.starts_with("-std=") && !f.starts_with("-W") && *f != "-g").cloned().collect();
        args.extend(l.defines.iter().cloned());
        // Warnings about a library help nobody here. The chip's compiler lets these pass.
        args.extend(["-w", "-Wno-narrowing", "-Wno-error=implicit-function-declaration", "-Wno-error=int-conversion", "-I.solder/sim"].map(String::from));
        let mut about = vec![common];
        if graph.settings.iter().any(|s| reach.contains(s)) {
            args.extend(search.own.iter().map(|d| format!("-I{}", shown(d))));
            about.push(mix(&search.own.iter().flat_map(|d| list(d, true)).filter(|p| HEADERS.contains(&extension(p).as_str())).map(|p| (shown(&p), fs::read(&p).ok())).collect::<Vec<_>>()));
        }
        args.extend(folders(&reach));
        args.extend(["-idirafter".to_string(), format!(".solder/sim/{}", STAND_INS.trim_end_matches('/'))]);
        about.extend(reach.iter().map(|r| headers(*r)));
        for source in &l.sources {
            let mut args = args.clone();
            args.extend(if extension(source) == "c" { ["-x", "c", "-std=gnu11"] } else { ["-x", "c++", "-std=gnu++17"] }.map(String::from));
            args.extend(["-c".into(), shown(source)]);
            let key = format!("{:016x}.o", mix(&(&about, &args, fs::read(source)?)));
            let object = format!("{OBJECTS}/{key}");
            if !objects.join(&key).is_file() && !kept.contains(&key) {
                args.extend(["-o".into(), object.clone()]);
                out.steps.push(Step { program: compiler.to_path_buf(), args });
            }
            if kept.insert(key) {
                out.objects.push(object);
            }
        }
    }
    for e in fs::read_dir(&objects)?.flatten() {
        if !kept.contains(&*e.file_name().to_string_lossy()) {
            let _ = fs::remove_file(e.path());
        }
    }
    if !used.is_empty() {
        let mut names: Vec<&str> = used.iter().map(|i| all[*i].name.as_str()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        out.notes.push(format!("Compiles the project's real libraries: {}.", names.join(", ")));
    }
    for &i in &used {
        let lacks = graph.missing.iter().find(|m| m.0 == Some(i) && of_the_core(&m.1));
        if let Some((_, name)) = lacks {
            out.notes.push(format!("{} uses {name} of the ESP32's own software, which Solder does not simulate. It may not compile or not do anything here.", all[i].name));
        }
    }
    if let Some(l) = used.iter().map(|i| &all[*i]).find(|l| !l.fits) {
        out.notes.push(format!("{} does not say that it works on the ESP32.", l.name));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
