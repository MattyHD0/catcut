// Prepara el ícono de la app a partir de assets/app_icon/catcut.svg:
// - icon_256.rgba: píxeles crudos para el ícono de la ventana y de la barra de tareas;
// - catcut.ico: varios tamaños, incrustado en el .exe para que el Explorador lo muestre.

use std::{env, fs, path::PathBuf};

const SVG: &str = "assets/app_icon/catcut.svg";
const ICO_SIZES: [u32; 7] = [16, 20, 24, 32, 48, 64, 256];

fn render(tree: &resvg::usvg::Tree, size: u32) -> resvg::tiny_skia::Pixmap {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).expect("tamaño de ícono válido");
    let scale = size as f32 / tree.size().width();
    resvg::render(tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap
}

/// Píxeles RGBA sin premultiplicar, como los espera la ventana.
fn rgba(pixmap: &resvg::tiny_skia::Pixmap) -> Vec<u8> {
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

/// Un .ico con cada tamaño guardado como PNG (formato admitido desde Windows Vista).
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, png) in images {
        let dim = if *size >= 256 { 0 } else { *size as u8 }; // 0 significa 256
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planos
        out.extend_from_slice(&32u16.to_le_bytes()); // bits por píxel
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in images {
        out.extend_from_slice(png);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed={SVG}");
    println!("cargo:rerun-if-changed=build.rs");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    let data = fs::read(SVG).expect("no se encontró el SVG del ícono");
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default())
        .expect("el SVG del ícono no es válido");

    fs::write(out_dir.join("icon_256.rgba"), rgba(&render(&tree, 256))).unwrap();

    let images: Vec<(u32, Vec<u8>)> = ICO_SIZES
        .iter()
        .map(|&size| (size, render(&tree, size).encode_png().unwrap()))
        .collect();
    let ico_path = out_dir.join("catcut.ico");
    fs::write(&ico_path, ico(&images)).unwrap();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("ProductName", "CatCut");
        res.set("FileDescription", "CatCut");
        res.compile().expect("no se pudo incrustar el ícono en el ejecutable");
    }
}
