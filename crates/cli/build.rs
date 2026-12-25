//! Compiles the small grammar that brings Solder's colours to the editor.

fn main() {
    println!("cargo:rerun-if-changed=grammar");
    // One copy for each language, which differ in how they make the scanner alone.
    for language in ["systemverilog", "verilog", "verilog_a", "verilog_ams", "spice"] {
        let mut build = cc::Build::new();
        build.include("grammar").file("grammar/parser.c").warnings(false);
        let own = format!("solder_{language}");
        build.define("tree_sitter_solder", own.as_str());
        build.define("tree_sitter_solder_external_scanner_create", format!("{own}_create").as_str());
        for part in ["destroy", "scan", "serialize", "deserialize"] {
            build.define(&format!("tree_sitter_solder_external_scanner_{part}"), format!("solder_scanner_{part}").as_str());
        }
        build.compile(&own);
    }
}
