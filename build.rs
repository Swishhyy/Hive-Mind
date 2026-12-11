//! Gives the Windows programs their icon, so Start, Search and Explorer can show it.

fn main() {
    println!("cargo:rerun-if-changed=packaging/hive-mind.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("packaging/hive-mind.ico");
        resource.set("ProductName", "Hive Mind");
        resource.set("FileDescription", "Hive Mind");
        resource.compile().expect("Could not add the icon to the Windows programs");
    }
}
