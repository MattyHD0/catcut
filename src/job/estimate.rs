//! Estimación del tamaño de salida cuando depende del contenido (modo calidad):
//! se codifica en segundo plano un fragmento corto del centro del tramo y se extrapola.

use std::io::Read;
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use crate::ffmpeg;
use crate::job::builder::{ExportSettings, sample_args};

/// Segundos de muestra.
const SAMPLE_SECS: f64 = 3.0;

/// Lanza la muestra. El resultado es el tamaño total estimado en bytes, o `None` si falló.
pub fn start(s: &ExportSettings, ctx: egui::Context) -> Receiver<Option<u64>> {
    let (tx, rx) = mpsc::channel();
    let dur = s.output_duration();
    let len = SAMPLE_SECS.min(dur).max(0.1);
    let from = s.start + (dur - len).max(0.0) / 2.0;
    let args = sample_args(s, from, len);
    let audio_bytes = s.audio_kbps() as f64 * 1000.0 / 8.0 * dur;
    thread::spawn(move || {
        let video_bytes_per_sec = measure(&args).map(|bytes| bytes as f64 / len);
        let total = video_bytes_per_sec.map(|v| (v * dur + audio_bytes) as u64);
        let _ = tx.send(total);
        ctx.request_repaint();
    });
    rx
}

/// Ejecuta ffmpeg y cuenta los bytes que produce.
fn measure(args: &[String]) -> Option<u64> {
    let mut child = ffmpeg::ffmpeg().ok()?.args(args).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        match out.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => total += n as u64,
            Err(_) => return None,
        }
    }
    child.wait().ok()?.success().then_some(total)
}
