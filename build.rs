//! Draws the app icon (src/icon.rs), saves it as assets/icon.png and icon.ico, and on Windows
//! puts it inside the program so Explorer and the taskbar show it.

#[path = "src/icon.rs"]
mod icon;

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());

    let big = icon::render(256);
    image::save_buffer(out.join("icon.png"), &big, 256, 256, image::ColorType::Rgba8).unwrap();
    let assets = manifest.join("assets");
    let _ = std::fs::create_dir_all(&assets);
    let _ = image::save_buffer(assets.join("icon.png"), &big, 256, 256, image::ColorType::Rgba8);

    // Windows .ico with the usual sizes
    let mut frames = Vec::new();
    for size in [16u32, 24, 32, 48, 64, 128, 256] {
        let px = if size == 256 { big.clone() } else { icon::render(size) };
        frames.push(image::codecs::ico::IcoFrame::as_png(&px, size, size, image::ExtendedColorType::Rgba8).unwrap());
    }
    let ico_path = assets.join("icon.ico");
    let file = std::fs::File::create(&ico_path).unwrap();
    image::codecs::ico::IcoEncoder::new(file).encode_images(&frames).unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("FileDescription", "Cutlist");
        res.set("ProductName", "Cutlist");
        if let Err(e) = res.compile() {
            // The program still works without an embedded icon; the window icon is set at run time.
            println!("cargo:warning=couldn't embed the icon in the .exe: {e}");
        }
    }
}
