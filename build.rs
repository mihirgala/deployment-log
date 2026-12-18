fn main() {
    println!("cargo:rerun-if-changed=packaging/deployment-log.rc");
    println!("cargo:rerun-if-changed=packaging/icon.ico");
    println!("cargo:rerun-if-env-changed=DEPLOYMENT_LOG_VERSION");
    // Release tags (v1.2.3) set the version reported by the app and updater.
    if let Ok(raw) = std::env::var("DEPLOYMENT_LOG_VERSION") {
        let trimmed = raw.trim();
        let version = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        if !version.is_empty() {
            println!("cargo:rustc-env=DEPLOYMENT_LOG_VERSION={version}");
        }
    }
    // GPUI loads resource ID 1 as the Windows window and taskbar icon.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let _ = embed_resource::compile("packaging/deployment-log.rc", embed_resource::NONE);
    }
}
