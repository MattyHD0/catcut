//! Ejecuta la exportación con FFmpeg en segundo plano, informa del progreso y permite cancelar.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::ffmpeg;

pub enum JobEvent {
    /// Fracción completada entre 0 y 1.
    Progress(f32),
    Done(PathBuf),
    Failed(String),
    Cancelled,
}

pub struct Job {
    pub events: Receiver<JobEvent>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Ejecuta `commands` en orden (dos en la codificación en dos pasadas).
/// `total_secs` es la duración esperada de la salida (0 para imágenes).
/// `temp_prefix`: archivos temporales que se borran al terminar (estadísticas de las pasadas).
pub fn start(commands: Vec<Vec<String>>, output: PathBuf, total_secs: f64, temp_prefix: Option<PathBuf>, ctx: egui::Context) -> Job {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    thread::spawn(move || {
        let count = commands.len().max(1);
        let mut event = JobEvent::Failed(tr!("job.nothing").into());
        for (i, args) in commands.iter().enumerate() {
            match run_one(args, i, count, total_secs, &flag, &tx, &ctx) {
                Ok(()) => event = JobEvent::Done(output.clone()),
                Err(e) => {
                    event = e;
                    break;
                }
            }
        }
        if matches!(event, JobEvent::Done(_)) && !output.is_file() {
            event = JobEvent::Failed(tr!("job.no_output").into());
        }
        if !matches!(event, JobEvent::Done(_)) {
            let _ = std::fs::remove_file(&output); // no dejar archivos a medias
        }
        if let Some(prefix) = temp_prefix {
            remove_with_prefix(&prefix);
        }
        let _ = tx.send(event);
        ctx.request_repaint();
    });
    Job { events: rx, cancel }
}

fn remove_with_prefix(prefix: &std::path::Path) {
    let (Some(dir), Some(name)) = (prefix.parent(), prefix.file_name()) else { return };
    let name = name.to_string_lossy().into_owned();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with(&name) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn run_one(args: &[String], index: usize, count: usize, total: f64, cancel: &AtomicBool, tx: &Sender<JobEvent>, ctx: &egui::Context) -> Result<(), JobEvent> {
    let mut cmd = ffmpeg::ffmpeg().map_err(|e| JobEvent::Failed(e.to_string()))?;
    cmd.args(["-y", "-nostats", "-progress", "pipe:1"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| JobEvent::Failed(tr!("job.start_failed", error = e)))?;

    // Progreso: ffmpeg escribe líneas `clave=valor`; `out_time_us` es el tiempo ya procesado.
    // Con varias pasadas, cada una ocupa una parte igual de la barra.
    let stdout = child.stdout.take();
    let progress_tx = tx.clone();
    let progress_ctx = ctx.clone();
    let progress = thread::spawn(move || {
        let Some(out) = stdout else { return };
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                if total > 0.0 {
                    let frac = (us / 1_000_000.0 / total).clamp(0.0, 1.0);
                    let overall = ((index as f64 + frac) / count as f64) as f32;
                    let _ = progress_tx.send(JobEvent::Progress(overall));
                    progress_ctx.request_repaint();
                }
            }
        }
    });

    let stderr = child.stderr.take();
    let errors = thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut text);
        }
        text
    });

    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = progress.join();
            return Err(JobEvent::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = progress.join();
                let err_text = errors.join().unwrap_or_default();
                if status.success() {
                    return Ok(());
                }
                let tail: Vec<&str> = err_text.lines().rev().take(6).collect();
                let msg = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
                return Err(JobEvent::Failed(if msg.is_empty() { tr!("job.failed").into() } else { msg }));
            }
            Ok(None) => thread::sleep(Duration::from_millis(80)),
            Err(e) => return Err(JobEvent::Failed(e.to_string())),
        }
    }
}

/// Pruebas con FFmpeg real sobre los archivos de `samples/`.
/// Se ejecutan con: `cargo test -- --ignored`
#[cfg(test)]
mod e2e {
    use std::path::Path;

    use crate::geometry::{CropRect, Resolution, Transform, largest_with_ratio, make_transform};
    use crate::job::builder::{AudioBitrate, CutMode, Encoding, ExportSettings, ImageFormat, SizeTarget, VideoCodec, build_commands, effective_mode, output_ext};
    use crate::media::preview::{fit_size, grab_frame};
    use crate::media::probe::{MediaKind, probe};
    use crate::mix::AudioMix;

    fn export(input: &str, kind: MediaKind, mode: CutMode, fmt: ImageFormat, start: f64, end: f64, transform: Transform) -> crate::media::probe::MediaInfo {
        export_with(input, kind, mode, fmt, start, end, transform, Encoding::default())
    }

    #[allow(clippy::too_many_arguments)]
    fn export_with(
        input: &str,
        kind: MediaKind,
        mode: CutMode,
        fmt: ImageFormat,
        start: f64,
        end: f64,
        transform: Transform,
        encoding: Encoding,
    ) -> crate::media::probe::MediaInfo {
        export_full(input, kind, mode, fmt, start, end, transform, encoding, None).0
    }

    /// Exporta y devuelve la información y la ruta (que el llamador debe borrar).
    #[allow(clippy::too_many_arguments)]
    fn export_full(
        input: &str,
        kind: MediaKind,
        mode: CutMode,
        fmt: ImageFormat,
        start: f64,
        end: f64,
        transform: Transform,
        encoding: Encoding,
        mix_override: Option<AudioMix>,
    ) -> (crate::media::probe::MediaInfo, std::path::PathBuf) {
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(input);
        let info = probe(&input).unwrap();
        assert_eq!(info.kind, kind);
        let keep_output = mix_override.is_some();
        let mix = mix_override.unwrap_or_else(|| AudioMix::from_tracks(&info.audio));
        let mode = effective_mode(kind, mode, &transform, &mix);
        let ext = output_ext(&input, kind, mode, fmt, None);
        // Nombre único: las pruebas corren en paralelo.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let out = std::env::temp_dir().join(format!("catcut_e2e_{}_{n}.{ext}", std::process::id()));
        let s = ExportSettings {
            input: input.clone(),
            output: out.clone(),
            kind,
            start,
            end,
            duration_total: info.duration,
            mode,
            image_format: fmt,
            anim: None,
            source_fps: info.video.as_ref().map(|v| v.fps).unwrap_or(0.0),
            transform,
            encoding,
            mix,
            source_audio_kbps: 256,
            pass_log: std::env::temp_dir().join(format!("catcut_e2e_pass_{}_{n}", std::process::id())),
        };
        for args in build_commands(&s) {
            let mut cmd = crate::ffmpeg::ffmpeg().unwrap();
            let status = cmd.arg("-y").args(&args).status().unwrap();
            assert!(status.success(), "ffmpeg falló con {args:?}");
        }
        super::remove_with_prefix(&s.pass_log);
        let result = probe(&out).unwrap();
        if !keep_output {
            std::fs::remove_file(&out).ok();
        }
        (result, out)
    }

    #[test]
    #[ignore = "requiere FFmpeg y samples/"]
    fn video_to_gif_and_webp() {
        use crate::job::builder::{Anim, AnimFormat};
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/prueba_2pistas.mp4");
        let info = probe(&input).unwrap();
        for (format, ext) in [(AnimFormat::Gif, "gif"), (AnimFormat::Webp, "webp")] {
            let out = std::env::temp_dir().join(format!("catcut_e2e_anim_{}.{ext}", std::process::id()));
            let s = ExportSettings {
                input: input.clone(),
                output: out.clone(),
                kind: MediaKind::Video,
                start: 2.0,
                end: 4.0,
                duration_total: info.duration,
                mode: CutMode::Precise,
                image_format: ImageFormat::Png,
                anim: Some(Anim { format, fps: 10, ..Anim::default() }),
                source_fps: 60.0,
                // Encuadre cuadrado y 240 px de lado.
                transform: make_transform(1920, 1080, Some(largest_with_ratio(1920.0, 1080.0, 1.0, (960.0, 540.0))), Resolution::Short(240)),
                encoding: Encoding::default(),
                mix: AudioMix::from_tracks(&info.audio),
                source_audio_kbps: 256,
                pass_log: std::env::temp_dir().join("catcut_e2e_anim_pass"),
            };
            for args in build_commands(&s) {
                let status = crate::ffmpeg::ffmpeg().unwrap().arg("-y").args(&args).status().unwrap();
                assert!(status.success(), "ffmpeg falló con {args:?}");
            }
            let bytes = std::fs::read(&out).unwrap();
            let frames = (format == AnimFormat::Gif).then(|| {
                let o = crate::ffmpeg::ffprobe()
                    .unwrap()
                    .args(["-v", "error", "-count_frames", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
                    .arg(&out)
                    .output()
                    .unwrap();
                String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().unwrap()
            });
            std::fs::remove_file(&out).ok();
            match format {
                AnimFormat::Gif => {
                    assert_eq!(&bytes[..6], b"GIF89a");
                    // Ancho y alto del lienzo (little-endian) en los bytes 6..10.
                    assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 240);
                    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 240);
                    // 2 s a 10 fps = unos 20 fotogramas.
                    let frames = frames.unwrap();
                    assert!((18..=22).contains(&frames), "fotogramas: {frames}");
                }
                AnimFormat::Webp => {
                    assert_eq!(&bytes[..4], b"RIFF");
                    assert_eq!(&bytes[8..12], b"WEBP");
                    assert!(bytes.windows(4).any(|w| w == b"ANIM"), "no es un WebP animado");
                }
            }
        }
    }

    /// Volumen máximo (dB) de una pista de audio, medido con volumedetect.
    fn max_volume(path: &Path, track: usize) -> f64 {
        let out = crate::ffmpeg::ffmpeg()
            .unwrap()
            .args(["-loglevel", "info", "-i"])
            .arg(path)
            .args(["-map", &format!("0:a:{track}"), "-af", "volumedetect", "-f", "null", "-"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        let line = text.lines().find(|l| l.contains("max_volume:")).expect("sin max_volume");
        line.split("max_volume:").nth(1).unwrap().trim().trim_end_matches(" dB").parse().unwrap()
    }

    #[test]
    #[ignore = "requiere FFmpeg y samples/"]
    fn mixer_mute_remove_and_merge() {
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/prueba_2pistas.mp4");
        let base = AudioMix::from_tracks(&probe(&input).unwrap().audio);

        // Pista 1 silenciada, pista 2 intacta; en modo rápido la imagen se copia.
        let mut m = base.clone();
        m.tracks[0].muted = true;
        let (info, out) = export_full("prueba_2pistas.mp4", MediaKind::Video, CutMode::Fast, ImageFormat::Png, 2.0, 5.0, Transform::default(), Encoding::default(), Some(m));
        assert_eq!(info.audio.len(), 2);
        assert!(max_volume(&out, 0) < -80.0, "la pista 1 debería estar en silencio");
        assert!(max_volume(&out, 1) > -30.0, "la pista 2 debería sonar");
        std::fs::remove_file(&out).ok();

        // Quitar la pista 2.
        let mut m = base.clone();
        m.tracks[1].include = false;
        let (info, out) = export_full("prueba_2pistas.mp4", MediaKind::Video, CutMode::Fast, ImageFormat::Png, 2.0, 5.0, Transform::default(), Encoding::default(), Some(m));
        assert_eq!(info.audio.len(), 1);
        std::fs::remove_file(&out).ok();

        // Unir las dos pistas en una, con encuadre (filtro de video y de audio a la vez).
        let mut m = base;
        m.merge = true;
        let t = make_transform(1920, 1080, None, Resolution::Short(360));
        let (info, out) = export_full("prueba_2pistas.mp4", MediaKind::Video, CutMode::Precise, ImageFormat::Png, 2.0, 5.0, t, Encoding::default(), Some(m));
        assert_eq!(info.audio.len(), 1);
        assert_eq!(info.video.unwrap().height, 360);
        std::fs::remove_file(&out).ok();
    }

    #[test]
    #[ignore = "requiere FFmpeg y samples/"]
    fn target_size_two_pass() {
        for codec in [VideoCodec::H264, VideoCodec::H265] {
            let enc = Encoding {
                codec,
                target: SizeTarget::Megabytes(2.0),
                audio: AudioBitrate::Kbps(96),
                ..Encoding::default()
            };
            let r = export_with("prueba_2pistas.mp4", MediaKind::Video, CutMode::Precise, ImageFormat::Png, 0.0, 10.0, Transform::default(), enc);
            // Debe caber en 2 MB decimales y no quedarse muy por debajo.
            assert!((1_500_000..=2_000_000).contains(&r.size_bytes), "{codec:?}: {} bytes", r.size_bytes);
            assert_eq!(r.audio.len(), 2);
        }
    }

    #[test]
    #[ignore = "requiere FFmpeg y samples/"]
    fn video_two_tracks() {
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/prueba_2pistas.mp4");
        let info = probe(&input).unwrap();
        assert_eq!(info.audio.len(), 2);
        assert_eq!(info.audio[1].title.as_deref(), Some("Mic"));
        let (w, h) = fit_size(1920, 1080, 1280, 720);
        let frame = grab_frame(&input, Some(19.99), w, h).unwrap();
        assert_eq!(frame.pixels.len(), (w * h * 4) as usize);

        let precise = export("prueba_2pistas.mp4", MediaKind::Video, CutMode::Precise, ImageFormat::Png, 3.0, 8.5, Transform::default());
        assert!((precise.duration - 5.5).abs() < 0.1, "duración {}", precise.duration);
        assert_eq!(precise.audio.len(), 2, "se conservan las dos pistas");

        let fast = export("prueba_2pistas.mp4", MediaKind::Video, CutMode::Fast, ImageFormat::Png, 3.0, 8.5, Transform::default());
        assert!(fast.duration > 4.0 && fast.duration < 9.0, "duración {}", fast.duration);
        assert_eq!(fast.audio.len(), 2);
    }

    #[test]
    #[ignore = "requiere FFmpeg y samples/"]
    fn crop_and_scale() {
        // Cuadrado centrado de 1080×1080 escalado a 720p, pedido en modo rápido: debe recodificar.
        let sq = largest_with_ratio(1920.0, 1080.0, 1.0, (960.0, 540.0));
        let t = make_transform(1920, 1080, Some(sq), Resolution::Short(720));
        let v = export("prueba_2pistas.mp4", MediaKind::Video, CutMode::Fast, ImageFormat::Png, 2.0, 4.0, t);
        let vi = v.video.unwrap();
        assert_eq!((vi.width, vi.height), (720, 720));
        assert!((v.duration - 2.0).abs() < 0.1, "duración {}", v.duration);

        // Imagen: recorte libre + 50 %
        let crop = CropRect { x: 100.0, y: 50.0, w: 400.0, h: 300.0 };
        let t = make_transform(800, 600, Some(crop), Resolution::Percent(50));
        let img = export("imagen.png", MediaKind::Image, CutMode::Fast, ImageFormat::Jpg, 0.0, 0.0, t);
        let ii = img.video.unwrap();
        assert_eq!((ii.width, ii.height), (200, 150));
    }

    #[test]
    #[ignore = "requiere FFmpeg y samples/"]
    fn audio_and_image() {
        let a = export("tono.mp3", MediaKind::Audio, CutMode::Precise, ImageFormat::Png, 1.0, 3.0, Transform::default());
        assert!((a.duration - 2.0).abs() < 0.1, "duración {}", a.duration);
        for fmt in ImageFormat::ALL {
            let img = export("imagen.png", MediaKind::Image, CutMode::Fast, fmt, 0.0, 0.0, Transform::default());
            assert_eq!(img.video.unwrap().width, 800, "{fmt:?}");
        }
    }
}
