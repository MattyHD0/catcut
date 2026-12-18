//! Fotogramas para el preview: FFmpeg decodifica y entrega RGBA crudo por stdout.
//!
//! Todo corre en hilos aparte. Cuando el receptor se descarta (la app ya no lo necesita),
//! el hilo lo detecta, cierra FFmpeg y termina.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;

use anyhow::{Context, bail};

use crate::ffmpeg::{self, secs_arg};

/// Imagen RGBA lista para subir como textura.
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u8>,
}

impl Rgba {
    pub fn to_color_image(&self) -> egui::ColorImage {
        egui::ColorImage::from_rgba_unmultiplied([self.w, self.h], &self.pixels)
    }
}

/// Ajusta (w, h) dentro de (max_w, max_h) conservando la proporción, con lados pares.
pub fn fit_size(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (max_w & !1, max_h & !1);
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64).min(1.0);
    let even = |v: f64| ((v.round() as u32) & !1).max(2);
    (even(w as f64 * scale), even(h as f64 * scale))
}

fn read_exact_or_eof(child: &mut Child, buf: &mut [u8]) -> bool {
    match child.stdout.as_mut() {
        Some(out) => out.read_exact(buf).is_ok(),
        None => false,
    }
}

/// Extrae un solo fotograma en el instante `t` (o la imagen completa si `t` es `None`).
pub fn grab_frame(path: &Path, t: Option<f64>, w: u32, h: u32) -> anyhow::Result<Rgba> {
    let attempt = |t: Option<f64>| -> anyhow::Result<Vec<u8>> {
        let mut cmd = ffmpeg::ffmpeg()?;
        if let Some(t) = t {
            cmd.args(["-ss", &secs_arg(t)]);
        }
        let out = cmd
            .arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-frames:v", "1", "-vf"])
            .arg(format!("scale={w}:{h}:flags=bilinear"))
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output()
            .context("No se pudo ejecutar ffmpeg")?;
        Ok(out.stdout)
    };
    let need = (w * h * 4) as usize;
    let mut pixels = attempt(t)?;
    // Muy cerca del final a veces no queda fotograma: se reintenta un poco antes.
    if pixels.len() < need {
        if let Some(t) = t {
            pixels = attempt(Some((t - 0.5).max(0.0)))?;
        }
    }
    if pixels.len() < need {
        bail!("No se pudo obtener el fotograma");
    }
    pixels.truncate(need);
    Ok(Rgba { w: w as usize, h: h as usize, pixels })
}

/// Pide un fotograma en segundo plano. El resultado llega con su número de petición.
pub fn grab_frame_async(path: PathBuf, t: Option<f64>, w: u32, h: u32, id: u64, ctx: egui::Context) -> Receiver<(u64, Option<Rgba>)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let frame = grab_frame(&path, t, w, h).ok();
        let _ = tx.send((id, frame));
        ctx.request_repaint();
    });
    rx
}

/// Fotograma de la reproducción, con su marca de tiempo en el archivo original.
pub struct TimedFrame {
    pub ts: f64,
    pub image: Rgba,
}

/// Reproduce video desde `from` hasta `to` a `fps` constantes, sin audio.
/// El canal es acotado: FFmpeg se frena solo si la interfaz no consume fotogramas.
pub fn play_video(path: PathBuf, from: f64, to: f64, w: u32, h: u32, fps: f64, ctx: egui::Context) -> Receiver<TimedFrame> {
    let (tx, rx): (SyncSender<TimedFrame>, _) = mpsc::sync_channel(8);
    thread::spawn(move || {
        let Ok(mut cmd) = ffmpeg::ffmpeg() else { return };
        let child = cmd
            .args(["-ss", &secs_arg(from)])
            .arg("-i")
            .arg(&path)
            .args(["-t", &secs_arg(to - from), "-map", "0:v:0", "-an", "-sn", "-vf"])
            .arg(format!("fps={fps},scale={w}:{h}:flags=bilinear"))
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return };
        let size = (w * h * 4) as usize;
        let mut n: u64 = 0;
        loop {
            let mut pixels = vec![0u8; size];
            if !read_exact_or_eof(&mut child, &mut pixels) {
                break;
            }
            let frame = TimedFrame { ts: from + n as f64 / fps, image: Rgba { w: w as usize, h: h as usize, pixels } };
            if tx.send(frame).is_err() {
                break; // la interfaz detuvo la reproducción
            }
            ctx.request_repaint();
            n += 1;
        }
        let _ = child.kill();
        let _ = child.wait();
    });
    rx
}

/// Genera `count` miniaturas repartidas por la duración. Llegan una a una con su índice.
pub fn thumbnails(path: PathBuf, duration: f64, count: usize, w: u32, h: u32, ctx: egui::Context) -> Receiver<(usize, Rgba)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for i in 0..count {
            let t = duration * (i as f64 + 0.5) / count as f64;
            if let Ok(img) = grab_frame(&path, Some(t), w, h) {
                if tx.send((i, img)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
    rx
}

/// Dibujo de la forma de onda de todo el audio (todas las pistas mezcladas).
pub fn waveform(path: PathBuf, tracks: usize, w: u32, h: u32, ctx: egui::Context) -> Receiver<Rgba> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let Ok(mut cmd) = ffmpeg::ffmpeg() else { return };
        let mix = audio_mix_filter(tracks);
        let out = cmd
            .arg("-i")
            .arg(&path)
            .arg("-filter_complex")
            .arg(format!("{mix}aformat=channel_layouts=mono,showwavespic=s={w}x{h}:scale=sqrt:colors=0x7fb2ff[wave]"))
            .args(["-map", "[wave]", "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output();
        if let Ok(out) = out {
            let need = (w * h * 4) as usize;
            if out.stdout.len() >= need {
                let mut pixels = out.stdout;
                pixels.truncate(need);
                let _ = tx.send(Rgba { w: w as usize, h: h as usize, pixels });
                ctx.request_repaint();
            }
        }
    });
    rx
}

/// Prefijo de `filter_complex` que junta todas las pistas de audio en una sola.
/// Termina en `,` para encadenar el siguiente filtro sobre la mezcla.
pub fn audio_mix_filter(tracks: usize) -> String {
    if tracks <= 1 {
        "[0:a:0]".to_string()
    } else {
        let inputs: String = (0..tracks).map(|i| format!("[0:a:{i}]")).collect();
        format!("{inputs}amix=inputs={tracks}:duration=longest:normalize=0,")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_ratio_and_even_sides() {
        assert_eq!(fit_size(1920, 1080, 960, 540), (960, 540));
        assert_eq!(fit_size(1080, 1920, 960, 540), (304, 540));
        assert_eq!(fit_size(641, 481, 960, 540), (640, 480));
    }
}
