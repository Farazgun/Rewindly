fn main() {
    println!("cargo:rerun-if-changed=LogoRewindly.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winres::WindowsResource::new()
            .set_icon("LogoRewindly.ico")
            .compile()
            .expect("embed LogoRewindly.ico");
    }
}
