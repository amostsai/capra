fn main() {
    println!("cargo:rerun-if-changed=tools/windows-capra.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("tools/windows-capra.ico")
            .set("ProductName", "capra")
            .set("FileDescription", "capra Screen Recorder")
            .compile()
            .expect("Unable to embed capra Windows icon");
    }
}
