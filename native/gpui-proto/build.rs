//! Embeds the app icon (resource 1, which GPUI uses for its windows) and the version information.
fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/badge-running.ico");
    println!("cargo:rerun-if-changed=assets/badge-needs.ico");
    println!("cargo:rerun-if-changed=assets/threadterm.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
}
