//! Audio del preview: FFmpeg decodifica a PCM `f32` y rodio lo reproduce.

use std::collections::VecDeque;
use std::io::Read;
use std::num::NonZero;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rodio::{MixerDeviceSink, Player, Source};

use crate::ffmpeg::{self, secs_arg};

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// Máximo de muestras en memoria (unos 2 segundos); FFmpeg espera si se llena.
const MAX_BUFFERED: usize = RATE as usize * CHANNELS as usize * 2;

struct Shared {
    samples: Mutex<VecDeque<f32>>,
    finished: AtomicBool,
    cancelled: AtomicBool,
}

/// Fuente de rodio que lee las muestras que va dejando el hilo de FFmpeg.
struct StreamSource {
    shared: Arc<Shared>,
}

impl Iterator for StreamSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.shared.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let sample = self.shared.samples.lock().ok()?.pop_front();
        match sample {
            Some(s) => Some(s),
            // Sin datos todavía: silencio, salvo que FFmpeg ya haya terminado.
            None if self.shared.finished.load(Ordering::Relaxed) => None,
            None => Some(0.0),
        }
    }
}

impl Source for StreamSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(CHANNELS).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Reproducción en curso. Al descartarla se detiene el sonido y FFmpeg.
pub struct AudioPlayback {
    shared: Arc<Shared>,
    player: Player,
}

impl Drop for AudioPlayback {
    fn drop(&mut self) {
        self.shared.cancelled.store(true, Ordering::Relaxed);
        self.player.stop();
    }
}

/// Salida de audio del sistema; se abre una vez y se reutiliza.
pub struct AudioOut {
    sink: MixerDeviceSink,
}

impl AudioOut {
    pub fn open() -> Option<Self> {
        let mut sink = rodio::DeviceSinkBuilder::open_default_sink().ok()?;
        sink.log_on_drop(false);
        Some(Self { sink })
    }

    /// Reproduce entre `from` y `to` el audio que produce `graph` (un `filter_complex` que termina en `[a]`).
    pub fn play(&self, path: PathBuf, graph: String, from: f64, to: f64) -> AudioPlayback {
        let shared = Arc::new(Shared {
            samples: Mutex::new(VecDeque::with_capacity(MAX_BUFFERED)),
            finished: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        });
        let worker = shared.clone();
        thread::spawn(move || {
            decode(&path, &graph, from, to, &worker);
            worker.finished.store(true, Ordering::Relaxed);
        });
        let player = Player::connect_new(self.sink.mixer());
        player.append(StreamSource { shared: shared.clone() });
        AudioPlayback { shared, player }
    }
}

fn decode(path: &PathBuf, graph: &str, from: f64, to: f64, shared: &Shared) {
    let Ok(mut cmd) = ffmpeg::ffmpeg() else { return };
    let child = cmd
        .args(["-ss", &secs_arg(from)])
        .arg("-i")
        .arg(path)
        .args(["-t", &secs_arg(to - from), "-filter_complex"])
        .arg(graph)
        .args(["-map", "[a]", "-ac", &CHANNELS.to_string(), "-ar", &RATE.to_string(), "-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return };
    let Some(mut out) = child.stdout.take() else { return };
    let mut buf = vec![0u8; 16 * 1024];
    let mut carry: Vec<u8> = Vec::new();
    loop {
        if shared.cancelled.load(Ordering::Relaxed) {
            break;
        }
        let full = shared.samples.lock().map(|s| s.len() >= MAX_BUFFERED).unwrap_or(true);
        if full {
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        let n = match out.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        carry.extend_from_slice(&buf[..n]);
        let whole = carry.len() / 4 * 4;
        if let Ok(mut samples) = shared.samples.lock() {
            samples.extend(carry[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        }
        carry.drain(..whole);
    }
    let _ = child.kill();
    let _ = child.wait();
}
