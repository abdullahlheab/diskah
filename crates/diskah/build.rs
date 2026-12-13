//! Gives diskah.exe its icon and the details Explorer shows about it.

fn main() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "diskah")
            .set("FileDescription", "diskah")
            .compile()
            .expect("the Windows SDK's resource compiler is needed");
    }
}
