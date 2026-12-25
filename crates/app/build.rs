//! Gives the Windows program its icon and name.

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/solder.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/solder.ico").set("ProductName", "Solder").set("FileDescription", "Solder");
        res.compile().expect("the icon goes into the program");
    }
}
