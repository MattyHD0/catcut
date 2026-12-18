//! Íconos de la interfaz: glifos SVG propios (relleno blanco, cuadrícula de 24 px) en `assets/icons/`.
//! Se incrustan en el ejecutable, así que no hace falta llevar la carpeta junto al .exe.

use egui::{Color32, Image, ImageSource, include_image, vec2};

/// Ícono cuadrado del tamaño indicado (en puntos).
pub fn img(src: ImageSource<'static>, size: f32) -> Image<'static> {
    Image::new(src).fit_to_exact_size(vec2(size, size))
}

/// Ícono teñido de un color (son blancos: el tinte los colorea directamente).
pub fn tinted(src: ImageSource<'static>, size: f32, color: Color32) -> Image<'static> {
    img(src, size).tint(color)
}

pub fn animation() -> ImageSource<'static> {
    include_image!("../assets/icons/animation.svg")
}

pub fn close() -> ImageSource<'static> {
    include_image!("../assets/icons/close.svg")
}

pub fn download() -> ImageSource<'static> {
    include_image!("../assets/icons/download.svg")
}

pub fn film() -> ImageSource<'static> {
    include_image!("../assets/icons/film.svg")
}

pub fn folder_open() -> ImageSource<'static> {
    include_image!("../assets/icons/folder_open.svg")
}

pub fn music() -> ImageSource<'static> {
    include_image!("../assets/icons/music.svg")
}

pub fn pause() -> ImageSource<'static> {
    include_image!("../assets/icons/pause.svg")
}

pub fn play() -> ImageSource<'static> {
    include_image!("../assets/icons/play.svg")
}

pub fn play_range() -> ImageSource<'static> {
    include_image!("../assets/icons/play_range.svg")
}

pub fn plus() -> ImageSource<'static> {
    include_image!("../assets/icons/plus.svg")
}

pub fn skip_end() -> ImageSource<'static> {
    include_image!("../assets/icons/skip_end.svg")
}

pub fn skip_start() -> ImageSource<'static> {
    include_image!("../assets/icons/skip_start.svg")
}

pub fn step_back() -> ImageSource<'static> {
    include_image!("../assets/icons/step_back.svg")
}

pub fn step_forward() -> ImageSource<'static> {
    include_image!("../assets/icons/step_forward.svg")
}

pub fn volume() -> ImageSource<'static> {
    include_image!("../assets/icons/volume.svg")
}

pub fn volume_off() -> ImageSource<'static> {
    include_image!("../assets/icons/volume_off.svg")
}
