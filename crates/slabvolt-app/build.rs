//! Embed the Slabvolt icon in the Windows `slabvolt-app.exe`.
//!
//! Explorer, shortcuts and the file's version resource then show the same
//! Logo D mark as the window. The window and taskbar icon at runtime still
//! come from `slabvolt_ui::brand::APP_ICON_PNG`. This is a no-op on non-Windows
//! targets so Linux and macOS CI can compile the build script.

fn main() {
    let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/brand/slabvolt.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if !icon.is_file() {
        panic!("Windows icon missing: {}", icon.display());
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon(icon.to_str().expect("icon path is UTF-8"));
    res.set("ProductName", "Slabvolt");
    res.set("FileDescription", "Slabvolt");
    if let Err(err) = res.compile() {
        panic!("failed to embed the Windows icon ({}): {err}", icon.display());
    }
}
