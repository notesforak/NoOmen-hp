// Gives hp-charge-limit-gui.exe its own icon (taskbar, title bar, Explorer).
// If the icon cannot be embedded the build still succeeds, just without it.
// NOTE: no manifest here. The window library already embeds one and a second makes the link fail (CVT1100).
// Administrator rights for the Omen tab are requested at start-up instead (src/omen/elevate.rs).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        if let Err(error) = res.compile() {
            println!("cargo:warning=could not embed the app icon: {error}");
        }
    }
}
