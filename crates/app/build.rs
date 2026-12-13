#[allow(dead_code)]
#[path = "src/art.rs"]
mod art;

use std::path::{Path, PathBuf};

const ICON_SIZES: &[u32] = &[16, 20, 24, 32, 40, 48, 64];
const PLUGIN_PACKAGE: &str = "../../streamdeck-plugin/dist/com.hindsight.replay.streamDeckPlugin";

fn main() {
    println!("cargo:rerun-if-changed=src/art.rs");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let icon_path = out_dir.join("hindsight.ico");
    write_ico(&icon_path).expect("writing app icon");
    write_assets(&out_dir).expect("writing embedded assets");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest = std::fs::read_to_string("assets/app.manifest").expect("reading app manifest");
        let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION is set by cargo");
        winresource::WindowsResource::new()
            .set_icon(icon_path.to_str().expect("utf-8 out dir"))
            .set_manifest(&manifest)
            .set("ProductName", "Hindsight")
            .set("FileDescription", "Hindsight replay clipper")
            .set("ProductVersion", &version)
            .set("FileVersion", &version)
            .set("OriginalFilename", "hindsight.exe")
            .compile()
            .expect("compiling windows resources");
    }
}

fn write_assets(out_dir: &Path) -> std::io::Result<()> {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"));
    let package = manifest_dir.join(PLUGIN_PACKAGE);
    println!("cargo:rerun-if-changed={}", package.display());
    let code = match package.canonicalize() {
        Ok(path) => format!(
            "pub const STREAM_DECK_PLUGIN: &[u8] = include_bytes!({:?});\n",
            path.display().to_string()
        ),
        Err(_) => {
            println!("cargo:warning=Stream Deck plugin package not found, run cargo xtask dist to embed it");
            "pub const STREAM_DECK_PLUGIN: &[u8] = &[];\n".to_string()
        }
    };
    std::fs::write(out_dir.join("assets.rs"), code)
}

fn write_ico(path: &Path) -> std::io::Result<()> {
    let style = art::MarkStyle {
        plate: Some(art::palette::INK),
        glyph: art::palette::PAPER,
        dot: art::palette::RED,
    };
    let images: Vec<Vec<u8>> = ICON_SIZES
        .iter()
        .map(|&size| bmp_entry(size, &art::render_mark(size, &style)))
        .collect();
    let mut file = Vec::new();
    file.extend_from_slice(&0u16.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (&size, image) in ICON_SIZES.iter().zip(&images) {
        file.push(size as u8);
        file.push(size as u8);
        file.push(0);
        file.push(0);
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&32u16.to_le_bytes());
        file.extend_from_slice(&(image.len() as u32).to_le_bytes());
        file.extend_from_slice(&offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for image in &images {
        file.extend_from_slice(image);
    }
    std::fs::write(path, file)
}

fn bmp_entry(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mask_row = size.div_ceil(32) * 4;
    let pixel_bytes = size * size * 4;
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes + mask_row * size).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    out.extend(std::iter::repeat_n(0u8, (mask_row * size) as usize));
    out
}
