fn main() {
    println!("cargo:rerun-if-changed=packaging/deployment-log.rc");
    println!("cargo:rerun-if-changed=packaging/icon.ico");
    // GPUI loads resource ID 1 as the Windows window and taskbar icon.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let _ = embed_resource::compile("packaging/deployment-log.rc", embed_resource::NONE);
    }
}
