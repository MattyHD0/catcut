//! Estado de la aplicación y layout: barra superior, preview al centro, panel de ajustes a la
//! derecha (todas las secciones visibles), línea de tiempo bajo el preview y barra de exportación.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::{Color32, RichText, TextureHandle, TextureOptions};

use crate::ffmpeg::{self, fmt_bytes, fmt_time, parse_time};
use crate::geometry::{self, Aspect, CropRect, Handle, Resolution, Transform};
use crate::job::builder::{self, Anim, AnimFormat, AudioBitrate, CutMode, Encoding, ExportSettings, ImageFormat, Quality, SizeTarget, Speed, VideoCodec};
use crate::job::estimate;
use crate::job::runner::{self, Job, JobEvent};
use crate::media::audio::{AudioOut, AudioPlayback};
use crate::media::preview::{self, Rgba, TimedFrame};
use crate::media::probe::{self, MediaInfo, MediaKind};
use crate::config;
use crate::icons;
use crate::mix::{self, AudioMix};
use crate::presets::{self, Preset, PresetData};
use crate::setup::{self, Phase, Setup};
use crate::timeline::{self, COLOR_A_B, DragTarget, TimelineEvent, TimelineView};
use crate::update::{self, Updater};

const PREVIEW_MAX: (u32, u32) = (1280, 720);
const THUMB_COUNT: usize = 20;
const THUMB_H: u32 = 56;
const MIN_CUT: f64 = 0.05;
const OPEN_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "avi", "m4v", "ts", "flv", "wmv", "gif", "mp3", "wav", "ogg", "opus", "flac", "m4a", "aac",
    "wma", "png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "avif",
];

pub struct CatCutApp {
    session: Option<Session>,
    error: Option<String>,
    presets: PresetState,
    /// Preferencias (modo avanzado), guardadas junto al ejecutable.
    config: config::Config,
    /// `None`: aún no se intentó abrir la salida de audio.
    audio_out: Option<Option<AudioOut>>,
    /// Pantalla de bienvenida para descargar FFmpeg; `None` cuando ya está disponible.
    setup: Option<Setup>,
    /// Archivo pasado al abrir la app, que se abre en cuanto FFmpeg esté listo.
    pending_open: Option<PathBuf>,
    /// Búsqueda e instalación de versiones nuevas.
    updater: Updater,
}

/// Presets del usuario y el formulario para guardar uno nuevo.
#[derive(Default)]
struct PresetState {
    user: Vec<Preset>,
    /// Nombre que se está escribiendo para guardar los ajustes actuales.
    naming: Option<String>,
    /// Dar el foco al campo del nombre en el próximo fotograma (solo al abrirlo).
    focus_name: bool,
    /// Último aviso (guardado, eliminado o error).
    message: Option<Result<String, String>>,
}

struct Playback {
    video: Option<Receiver<TimedFrame>>,
    next: Option<TimedFrame>,
    _audio: Option<AudioPlayback>,
    from: f64,
    to: f64,
    started: Option<Instant>,
    /// Reproduce solo el tramo A–B (y lo repite si el bucle está activo).
    ab: bool,
}

impl Playback {
    fn clock(&self) -> f64 {
        match self.started {
            Some(s) => self.from + s.elapsed().as_secs_f64(),
            None => self.from,
        }
    }
}

/// Estimación de tamaño por muestra (solo en modo calidad, que depende del contenido).
enum EstimateState {
    /// Ajustes cambiados en este instante; se espera un poco antes de medir.
    Waiting { key: String, since: Instant },
    Running { key: String, rx: Receiver<Option<u64>> },
    Done { key: String, bytes: Option<u64> },
    Off,
}

impl EstimateState {
    fn key(&self) -> Option<&str> {
        match self {
            Self::Waiting { key, .. } | Self::Running { key, .. } | Self::Done { key, .. } => Some(key),
            Self::Off => None,
        }
    }
}

/// Lo que se muestra junto al botón Exportar.
enum SizeInfo {
    Approx(u64),
    /// Megabytes pedidos.
    Target(f64),
    Calculating,
    Unknown,
}

struct Session {
    info: MediaInfo,
    preview_size: (u32, u32),
    frame: Option<TextureHandle>,
    seek_rx: Option<Receiver<(u64, Option<Rgba>)>>,
    seek_id: u64,
    seek_pending: Option<f64>,

    playhead: f64,
    a: f64,
    b: f64,
    a_text: String,
    b_text: String,
    loop_ab: bool,
    playback: Option<Playback>,
    drag: Option<DragTarget>,

    thumbs: Vec<Option<TextureHandle>>,
    thumbs_rx: Option<Receiver<(usize, Rgba)>>,
    wave: Option<TextureHandle>,
    wave_rx: Option<Receiver<Rgba>>,

    /// Tamaño del original (ya rotado), en píxeles.
    src_size: (u32, u32),
    crop_on: bool,
    crop: CropRect,
    aspect: Aspect,
    /// Tirador arrastrado, rectángulo al empezar y punto de inicio (en píxeles del original).
    crop_drag: Option<(Handle, CropRect, egui::Pos2)>,
    /// Modo imán: al mover, el recuadro se pega al centro y a los bordes.
    snap: bool,
    snapped: geometry::Snapped,
    resolution: Resolution,
    custom: (u32, u32),
    lock_custom: bool,

    encoding: Encoding,
    estimate: EstimateState,
    mix: AudioMix,
    /// La mezcla cambió: el preview se reinicia para escucharla en cuanto se suelte el control.
    mix_dirty: bool,

    mode: CutMode,
    image_format: ImageFormat,
    /// Video exportado como GIF / WebP animado (`None` = video normal).
    anim_out: Option<AnimFormat>,
    anim: Anim,
    /// Se bajó la resolución sola al elegir GIF (para avisarlo).
    anim_auto_res: bool,
    /// Ajustes tal como quedaron al aplicar el último preset (para resaltarlo mientras no se toque nada).
    preset_applied: Option<(String, PresetData)>,
    out_dir: PathBuf,
    out_stem: String,
    job: Option<Job>,
    progress: f32,
    result: Option<Result<PathBuf, String>>,
}

impl Session {
    fn new(info: MediaInfo, ctx: &egui::Context) -> Self {
        let (vw, vh) = info.video.as_ref().map(|v| (v.width, v.height)).unwrap_or((0, 0));
        let preview_size = preview::fit_size(vw, vh, PREVIEW_MAX.0, PREVIEW_MAX.1);
        let path = info.path.clone();

        let (thumbs, thumbs_rx) = if info.kind == MediaKind::Video {
            let (tw, th) = preview::fit_size(vw, vh, THUMB_H * 3, THUMB_H);
            let rx = preview::thumbnails(path.clone(), info.duration, THUMB_COUNT, tw, th, ctx.clone());
            (vec![None; THUMB_COUNT], Some(rx))
        } else {
            (Vec::new(), None)
        };
        let wave_rx = (info.kind != MediaKind::Image && !info.audio.is_empty())
            .then(|| preview::waveform(path.clone(), info.audio.len(), 2000, if info.kind == MediaKind::Audio { 112 } else { 68 }, ctx.clone()));

        let image_format = match info.kind {
            MediaKind::Image => {
                let ext = info.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                // Por defecto se propone un formato distinto al original.
                if ImageFormat::from_ext(&ext) == Some(ImageFormat::Png) { ImageFormat::Jpg } else { ImageFormat::Png }
            }
            _ => ImageFormat::Png,
        };
        let suffix = if info.kind == MediaKind::Image { tr!("file.suffix_converted") } else { tr!("file.suffix_cut") };
        let stem = info.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| tr!("file.default_name").into());
        let out_dir = info.path.parent().map(Path::to_path_buf).unwrap_or_default();

        let mut s = Session {
            preview_size,
            frame: None,
            seek_rx: None,
            seek_id: 0,
            seek_pending: None,
            playhead: 0.0,
            a: 0.0,
            b: info.duration,
            a_text: fmt_time(0.0),
            b_text: fmt_time(info.duration),
            loop_ab: true,
            playback: None,
            drag: None,
            thumbs,
            thumbs_rx,
            wave: None,
            wave_rx,
            src_size: (vw, vh),
            crop_on: false,
            crop: CropRect::full(vw as f32, vh as f32),
            aspect: Aspect::Free,
            crop_drag: None,
            snap: true,
            snapped: geometry::Snapped::default(),
            resolution: Resolution::Original,
            custom: (vw, vh),
            lock_custom: true,
            encoding: Encoding::default(),
            estimate: EstimateState::Off,
            mix: AudioMix::from_tracks(&info.audio),
            mix_dirty: false,
            mode: CutMode::Fast,
            image_format,
            anim_out: None,
            anim: Anim::default(),
            anim_auto_res: false,
            preset_applied: None,
            out_dir,
            out_stem: format!("{stem}{suffix}"),
            job: None,
            progress: 0.0,
            result: None,
            info,
        };
        s.out_stem = s.unique_stem(&s.out_stem.clone());
        // Recién abierto, los ajustes son los de "Sin cambios" (o el preset que coincida).
        let now = s.snapshot();
        s.preset_applied = presets::builtins()
            .into_iter()
            .find(|p| p.kind == s.info.kind && p.data == now)
            .map(|p| (p.name, now));
        if s.info.kind != MediaKind::Audio {
            s.request_frame(ctx, 0.0);
        }
        s
    }

    /// Recorte y escala que se aplicarán al exportar.
    fn transform(&self) -> Transform {
        if self.info.kind == MediaKind::Audio {
            return Transform::default();
        }
        let (w, h) = self.src_size;
        geometry::make_transform(w, h, self.crop_on.then_some(self.crop), self.resolution)
    }

    fn effective_mode(&self) -> CutMode {
        if self.is_anim() {
            return CutMode::Precise;
        }
        builder::effective_mode(self.info.kind, self.mode, &self.transform(), &self.mix)
    }

    fn is_anim(&self) -> bool {
        self.info.kind == MediaKind::Video && self.anim_out.is_some()
    }

    /// Cambia entre video, GIF y WebP animado.
    fn set_anim_out(&mut self, out: Option<AnimFormat>) {
        if out == self.anim_out {
            return;
        }
        if out.is_some() && self.anim_out.is_none() {
            // Un GIF a resolución completa pesa muchísimo: se propone 480p si no se eligió otra.
            let short = self.src_size.0.min(self.src_size.1);
            self.anim_auto_res = self.resolution == Resolution::Original && short > 480;
            if self.anim_auto_res {
                self.resolution = Resolution::Short(480);
            }
        } else if out.is_none() {
            if self.anim_auto_res && self.resolution == Resolution::Short(480) {
                self.resolution = Resolution::Original;
            }
            self.anim_auto_res = false;
        }
        self.anim_out = out;
        if let Some(f) = out {
            self.anim.format = f;
        }
        // La extensión cambió: se vuelve a buscar el primer nombre libre ("clip_recorte", no "(2)").
        let base = self.out_stem.clone();
        self.out_stem = self.unique_stem(&base);
    }

    /// Ajustes actuales en forma de preset.
    fn snapshot(&self) -> PresetData {
        let video = self.info.kind == MediaKind::Video;
        PresetData {
            mode: self.mode,
            resolution: self.resolution,
            aspect: (self.crop_on && self.aspect != Aspect::Free).then_some(self.aspect),
            encoding: self.encoding,
            anim_out: if video { self.anim_out } else { None },
            anim: self.anim,
            merge_tracks: self.mix.merge,
            image_format: self.image_format,
        }
    }

    fn apply_preset(&mut self, name: &str, d: &PresetData) {
        let kind = self.info.kind;
        if kind == MediaKind::Video {
            self.anim_out = d.anim_out;
            self.anim = Anim { format: d.anim_out.unwrap_or(self.anim.format), ..d.anim };
            self.anim_auto_res = false;
        }
        if kind != MediaKind::Audio {
            // El recorte del preset se centra en la imagen.
            self.reset_crop();
            if let Some(a) = d.aspect {
                self.set_aspect(a);
            }
            self.resolution = d.resolution;
            // Nunca agrandar: si el preset pide más que el original, se deja el original.
            let (cw, ch) = self.cropped_size();
            if let Resolution::Short(p) = self.resolution {
                if p >= cw.min(ch) {
                    self.resolution = Resolution::Original;
                }
            }
            if let Resolution::Custom(w, h) = self.resolution {
                self.custom = (w, h);
            }
        }
        if kind == MediaKind::Image {
            self.image_format = d.image_format;
        }
        self.encoding = d.encoding;
        self.mode = d.mode;
        self.mix.merge = d.merge_tracks;
        let base = self.out_stem.clone();
        self.out_stem = self.unique_stem(&base);
        self.preset_applied = Some((name.to_string(), self.snapshot()));
    }

    /// Nombre del preset aplicado, si los ajustes no se tocaron desde entonces.
    fn active_preset(&self) -> Option<&str> {
        let (name, data) = self.preset_applied.as_ref()?;
        (*data == self.snapshot()).then_some(name.as_str())
    }

    fn out_ext(&self) -> String {
        builder::output_ext(&self.info.path, self.info.kind, self.effective_mode(), self.image_format, self.anim_out)
    }

    /// Tamaño tras el recorte (antes de escalar).
    fn cropped_size(&self) -> (u32, u32) {
        let (w, h) = self.src_size;
        match self.transform().crop {
            Some((_, _, cw, ch)) => (cw, ch),
            None => (w, h),
        }
    }

    fn output_size(&self) -> (u32, u32) {
        let (bw, bh) = self.cropped_size();
        match self.transform().scale {
            Some(size) => size,
            None => (bw, bh),
        }
    }

    fn set_aspect(&mut self, aspect: Aspect) {
        self.aspect = aspect;
        self.crop_on = true;
        let (bw, bh) = (self.src_size.0 as f32, self.src_size.1 as f32);
        if let Some(r) = aspect.ratio(bw, bh) {
            self.crop = geometry::largest_with_ratio(bw, bh, r, self.crop.center());
        }
    }

    fn reset_crop(&mut self) {
        self.crop = CropRect::full(self.src_size.0 as f32, self.src_size.1 as f32);
        self.crop_on = false;
        self.aspect = Aspect::Free;
    }

    fn output_path(&self) -> PathBuf {
        let ext = self.out_ext();
        self.out_dir.join(format!("{}.{ext}", self.out_stem))
    }

    /// Evita pisar un archivo existente al proponer el nombre por defecto.
    fn unique_stem(&self, base: &str) -> String {
        let ext = self.out_ext();
        // "clip_recorte (2)" → "clip_recorte", para numerar (3), (4)… y no "(2) (2)".
        let base = match base.rsplit_once(" (") {
            Some((head, tail)) if tail.strip_suffix(')').is_some_and(|n| n.parse::<u32>().is_ok()) => head,
            _ => base,
        };
        let mut stem = base.to_string();
        let mut n = 2;
        while self.out_dir.join(format!("{stem}.{ext}")).exists() {
            stem = format!("{base} ({n})");
            n += 1;
        }
        stem
    }

    fn is_timed(&self) -> bool {
        self.info.kind != MediaKind::Image
    }

    // ---------- preview ----------

    fn request_frame(&mut self, ctx: &egui::Context, t: f64) {
        if self.info.kind == MediaKind::Audio {
            return;
        }
        if self.seek_rx.is_some() {
            self.seek_pending = Some(t); // se pedirá cuando termine el actual
            return;
        }
        self.seek_id += 1;
        let (w, h) = self.preview_size;
        let at = (self.info.kind == MediaKind::Video).then_some(t);
        self.seek_rx = Some(preview::grab_frame_async(self.info.path.clone(), at, w, h, self.seek_id, ctx.clone()));
    }

    fn show_image(&mut self, ctx: &egui::Context, img: &Rgba) {
        let image = img.to_color_image();
        match &mut self.frame {
            Some(tex) => tex.set(image, TextureOptions::LINEAR),
            None => self.frame = Some(ctx.load_texture("preview", image, TextureOptions::LINEAR)),
        }
    }

    fn seek(&mut self, ctx: &egui::Context, t: f64) {
        self.stop();
        self.playhead = t.clamp(0.0, self.info.duration);
        self.request_frame(ctx, self.playhead);
    }

    fn step(&mut self, ctx: &egui::Context, delta: f64) {
        let t = self.playback.as_ref().map(Playback::clock).unwrap_or(self.playhead) + delta;
        self.seek(ctx, t);
    }

    // ---------- reproducción ----------

    fn is_playing(&self) -> bool {
        self.playback.is_some()
    }

    fn stop(&mut self) {
        if let Some(p) = self.playback.take() {
            self.playhead = p.clock().min(self.info.duration);
        }
    }

    fn play(&mut self, ctx: &egui::Context, audio_out: Option<&AudioOut>, from: f64, to: f64, ab: bool) {
        self.playback = None;
        let info = &self.info;
        let video = (info.kind == MediaKind::Video).then(|| {
            let fps = info.video.as_ref().map(|v| v.fps).filter(|f| *f > 0.0).unwrap_or(30.0).min(30.0);
            let (w, h) = self.preview_size;
            preview::play_video(info.path.clone(), from, to, w, h, fps, ctx.clone())
        });
        let audio = match audio_out {
            Some(out) => self.mix.preview_graph().map(|g| out.play(info.path.clone(), g, from, to)),
            None => None,
        };
        let started = video.is_none().then(Instant::now);
        self.playback = Some(Playback { video, next: None, _audio: audio, from, to, started, ab });
        self.playhead = from;
    }

    fn toggle_play(&mut self, ctx: &egui::Context, audio_out: Option<&AudioOut>) {
        if self.is_playing() {
            self.stop();
            self.request_frame(ctx, self.playhead);
        } else {
            let from = if self.playhead >= self.info.duration - 0.05 { 0.0 } else { self.playhead };
            self.play(ctx, audio_out, from, self.info.duration, false);
        }
    }

    fn play_cut(&mut self, ctx: &egui::Context, audio_out: Option<&AudioOut>) {
        self.play(ctx, audio_out, self.a, self.b, true);
    }

    // ---------- A / B ----------

    fn set_a(&mut self, ctx: &egui::Context, t: f64) {
        self.a = t.clamp(0.0, (self.b - MIN_CUT).max(0.0));
        self.a_text = fmt_time(self.a);
        self.seek(ctx, self.a);
    }

    fn set_b(&mut self, ctx: &egui::Context, t: f64) {
        self.b = t.clamp((self.a + MIN_CUT).min(self.info.duration), self.info.duration);
        self.b_text = fmt_time(self.b);
        self.seek(ctx, self.b);
    }

    // ---------- trabajo de fondo ----------

    fn poll(&mut self, ctx: &egui::Context, audio_out: Option<&AudioOut>) {
        // Fotograma pedido al buscar
        if let Some(rx) = &self.seek_rx {
            match rx.try_recv() {
                Ok((id, img)) => {
                    self.seek_rx = None;
                    if let (Some(img), true) = (img, id == self.seek_id && !self.is_playing()) {
                        self.show_image(ctx, &img);
                    }
                    if let Some(t) = self.seek_pending.take() {
                        self.request_frame(ctx, t);
                    }
                }
                Err(TryRecvError::Disconnected) => self.seek_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.thumbs_rx {
            loop {
                match rx.try_recv() {
                    Ok((i, img)) => {
                        let tex = ctx.load_texture(format!("thumb{i}"), img.to_color_image(), TextureOptions::LINEAR);
                        if let Some(slot) = self.thumbs.get_mut(i) {
                            *slot = Some(tex);
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.thumbs_rx = None;
                        break;
                    }
                }
            }
        }

        if let Some(rx) = &self.wave_rx {
            match rx.try_recv() {
                Ok(img) => {
                    self.wave = Some(ctx.load_texture("wave", img.to_color_image(), TextureOptions::LINEAR));
                    self.wave_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.wave_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        self.poll_playback(ctx, audio_out);
        self.poll_job();
        self.poll_estimate(ctx);
        if self.mix_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.mix_dirty = false;
            if let Some(pb) = &self.playback {
                let (t, to, ab) = (pb.clock(), pb.to, pb.ab);
                self.play(ctx, audio_out, t, to, ab);
            }
        }
    }

    /// El video se recomprime por calidad: el tamaño solo se puede estimar con una muestra.
    fn needs_sample(&self) -> bool {
        self.is_anim()
            || (self.info.kind == MediaKind::Video
                && self.effective_mode() == CutMode::Precise
                && matches!(self.encoding.target, SizeTarget::Quality(_)))
    }

    fn poll_estimate(&mut self, ctx: &egui::Context) {
        if !self.needs_sample() {
            self.estimate = EstimateState::Off;
            return;
        }
        let key = format!("{:?}|{:?}|{:?}|{:?}|{:.2}|{:.2}", self.encoding, self.anim_out, self.anim, self.transform(), self.a, self.b);
        if self.estimate.key() != Some(key.as_str()) {
            self.estimate = EstimateState::Waiting { key, since: Instant::now() };
        }
        match &self.estimate {
            // Se espera a que el usuario deje de mover controles y no se mide mientras exporta.
            EstimateState::Waiting { key, since } => {
                if since.elapsed() >= Duration::from_millis(700) && self.job.is_none() {
                    let rx = estimate::start(&self.export_settings(), ctx.clone());
                    self.estimate = EstimateState::Running { key: key.clone(), rx };
                } else {
                    ctx.request_repaint_after(Duration::from_millis(150));
                }
            }
            EstimateState::Running { key, rx } => {
                if let Ok(bytes) = rx.try_recv() {
                    self.estimate = EstimateState::Done { key: key.clone(), bytes };
                }
            }
            EstimateState::Done { .. } | EstimateState::Off => {}
        }
    }

    fn size_info(&self) -> SizeInfo {
        let clip = (self.b - self.a).max(0.0);
        let fraction = if self.info.duration > 0.0 { clip / self.info.duration } else { 1.0 };
        match self.info.kind {
            MediaKind::Image => SizeInfo::Unknown,
            MediaKind::Video if self.is_anim() => match &self.estimate {
                EstimateState::Done { bytes: Some(b), .. } => SizeInfo::Approx(*b),
                EstimateState::Done { bytes: None, .. } | EstimateState::Off => SizeInfo::Unknown,
                _ => SizeInfo::Calculating,
            },
            _ if self.effective_mode() == CutMode::Fast => SizeInfo::Approx((self.info.size_bytes as f64 * fraction) as u64),
            MediaKind::Audio => match self.encoding.audio {
                AudioBitrate::Kbps(k) => SizeInfo::Approx((k as f64 * 1000.0 / 8.0 * clip * self.mix.output_track_count() as f64) as u64),
                AudioBitrate::Keep => SizeInfo::Unknown,
            },
            MediaKind::Video => match self.encoding.target {
                SizeTarget::Megabytes(mb) => SizeInfo::Target(mb),
                SizeTarget::Quality(_) => match &self.estimate {
                    EstimateState::Done { bytes: Some(b), .. } => SizeInfo::Approx(*b),
                    EstimateState::Done { bytes: None, .. } | EstimateState::Off => SizeInfo::Unknown,
                    _ => SizeInfo::Calculating,
                },
            },
        }
    }

    fn poll_playback(&mut self, ctx: &egui::Context, audio_out: Option<&AudioOut>) {
        let Some(pb) = &mut self.playback else { return };
        let mut shown: Option<TimedFrame> = None;
        if let Some(rx) = &pb.video {
            loop {
                if pb.next.is_none() {
                    match rx.try_recv() {
                        Ok(f) => pb.next = Some(f),
                        Err(_) => break,
                    }
                }
                // El reloj arranca con el primer fotograma, para no ir por delante del video.
                if pb.started.is_none() {
                    pb.started = Some(Instant::now());
                }
                let clock = pb.clock();
                match &pb.next {
                    Some(f) if f.ts <= clock => shown = pb.next.take(),
                    _ => break,
                }
            }
        }
        let clock = pb.clock();
        let (to, ab) = (pb.to, pb.ab);
        if let Some(f) = shown {
            self.show_image(ctx, &f.image);
        }
        self.playhead = clock.min(to);
        if clock >= to {
            if ab && self.loop_ab {
                self.play_cut(ctx, audio_out);
            } else {
                self.playback = None;
                self.playhead = to;
            }
        }
        ctx.request_repaint();
    }

    fn poll_job(&mut self) {
        let Some(job) = &self.job else { return };
        while let Ok(ev) = job.events.try_recv() {
            match ev {
                JobEvent::Progress(p) => self.progress = p,
                JobEvent::Done(path) => {
                    // El siguiente export propone un nombre nuevo para no pisar este.
                    let base = self.out_stem.clone();
                    self.out_stem = self.unique_stem(&base);
                    self.result = Some(Ok(path));
                    self.job = None;
                    break;
                }
                JobEvent::Failed(msg) => {
                    self.result = Some(Err(msg));
                    self.job = None;
                    break;
                }
                JobEvent::Cancelled => {
                    self.result = Some(Err(tr!("export.cancelled").into()));
                    self.job = None;
                    break;
                }
            }
        }
    }

    fn export_settings(&self) -> ExportSettings {
        ExportSettings {
            input: self.info.path.clone(),
            output: self.output_path(),
            kind: self.info.kind,
            start: self.a,
            end: self.b,
            duration_total: self.info.duration,
            mode: self.effective_mode(),
            image_format: self.image_format,
            anim: self.anim_out.map(|format| Anim { format, ..self.anim }),
            source_fps: self.info.video.as_ref().map(|v| v.fps).unwrap_or(0.0),
            transform: self.transform(),
            encoding: self.encoding,
            mix: self.mix.clone(),
            source_audio_kbps: self.info.audio.iter().map(|t| t.bitrate.map(|b| (b / 1000) as u32).unwrap_or(128)).sum(),
            pass_log: std::env::temp_dir().join(format!("catcut_pass_{}", std::process::id())),
        }
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let settings = self.export_settings();
        if same_file(&settings.output, &settings.input) {
            self.result = Some(Err(tr!("export.same_file").into()));
            return;
        }
        if self.is_timed() && settings.output_duration() < MIN_CUT {
            self.result = Some(Err(tr!("export.too_short").into()));
            return;
        }
        if self.info.kind == MediaKind::Audio && self.mix.included_count() == 0 {
            self.result = Some(Err(tr!("export.no_tracks").into()));
            return;
        }
        self.stop();
        let commands = builder::build_commands(&settings);
        self.progress = 0.0;
        self.result = None;
        self.job = Some(runner::start(
            commands,
            settings.output.clone(),
            settings.output_duration(),
            Some(settings.pass_log.clone()),
            ctx.clone(),
        ));
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn reveal_in_folder(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = path.parent() {
            let _ = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(dir).spawn();
        }
    }
}

// =====================================================================

impl CatCutApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let config = config::load();
        crate::i18n::init(config.language.as_deref());
        ffmpeg::set_custom_dir(config.ffmpeg_dir.clone());
        let updater = Updater::start(&cc.egui_ctx, config.check_updates);
        let mut app = Self {
            session: None,
            error: None,
            presets: PresetState::default(),
            config,
            audio_out: None,
            setup: None,
            pending_open: None,
            updater,
        };
        match presets::load_user() {
            Ok(user) => app.presets.user = user,
            Err(e) => app.presets.message = Some(Err(e)),
        }
        if ffmpeg::tools().is_none() {
            app.setup = Some(Setup::start(&cc.egui_ctx));
            app.pending_open = initial_file;
        } else if let Some(path) = initial_file {
            app.open(&cc.egui_ctx, &path);
        }
        app
    }

    fn open(&mut self, ctx: &egui::Context, path: &Path) {
        if self.setup.is_some() {
            self.error = Some(tr!("open.need_ffmpeg").into());
            return;
        }
        if self.session.as_ref().is_some_and(|s| s.job.is_some()) {
            self.error = Some(tr!("open.busy").into());
            return;
        }
        match probe::probe(path) {
            Ok(info) => {
                self.session = Some(Session::new(info, ctx));
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn pick_file(&mut self, ctx: &egui::Context) {
        let file = rfd::FileDialog::new()
            .set_title(tr!("open.dialog_title"))
            .add_filter(tr!("open.filter_media"), OPEN_EXTENSIONS)
            .add_filter(tr!("open.filter_all"), &["*"])
            .pick_file();
        if let Some(path) = file {
            self.open(ctx, &path);
        }
    }

    fn audio_out(&mut self) -> Option<&AudioOut> {
        self.audio_out.get_or_insert_with(AudioOut::open).as_ref()
    }

    fn handle_drop(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.open(ctx, &path);
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let Some(s) = &self.session else { return };
        if !s.is_timed() {
            return;
        }
        let step = s.info.frame_step();
        let (space, key_i, key_o, left, right, home, end, key_l, shift) = ctx.input(|i| {
            use egui::Key;
            (
                i.key_pressed(Key::Space),
                i.key_pressed(Key::I),
                i.key_pressed(Key::O),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
                i.key_pressed(Key::L),
                i.modifiers.shift,
            )
        });
        let jump = if shift { 1.0 } else { step };
        // La salida de audio se abre antes de tomar prestada la sesión.
        if space {
            self.audio_out();
        }
        let audio = self.audio_out.as_ref().and_then(|a| a.as_ref());
        let Some(s) = &mut self.session else { return };
        if space {
            s.toggle_play(ctx, audio);
        }
        if key_i {
            let t = s.playback.as_ref().map(Playback::clock).unwrap_or(s.playhead);
            s.set_a(ctx, t);
        }
        if key_o {
            let t = s.playback.as_ref().map(Playback::clock).unwrap_or(s.playhead);
            s.set_b(ctx, t);
        }
        if left {
            s.step(ctx, -jump);
        }
        if right {
            s.step(ctx, jump);
        }
        if home {
            s.seek(ctx, s.a);
        }
        if end {
            s.seek(ctx, s.b);
        }
        if key_l {
            s.loop_ab = !s.loop_ab;
        }
    }

    // ---------- paneles ----------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Primero la parte derecha (modo avanzado e idioma); el nombre del archivo ocupa lo que sobre y se recorta con "…".
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                let hint = tr!("top.advanced_hint");
                let mut on = self.config.advanced;
                let switch = toggle_switch(ui, &mut on).on_hover_text(hint);
                let label = ui.add(egui::Label::new(RichText::new(tr!("top.advanced")).size(15.0)).sense(egui::Sense::click())).on_hover_text(hint);
                if label.clicked() {
                    on = !on;
                }
                if switch.changed() || label.clicked() {
                    self.config.advanced = on;
                    config::save(&self.config);
                }
                ui.add_space(12.0);
                self.language_picker(ui);
                if let Some(release) = self.updater.offered() {
                    ui.add_space(8.0);
                    if update_button(ui, &release.version).clicked() {
                        self.updater.dialog_open = true;
                    }
                }
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| self.top_bar_left(ui, &ctx));
            });
        });
    }

    /// Logo, versión, "Abrir archivo" y el nombre del archivo abierto (recortado si no cabe).
    fn top_bar_left(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(4.0);
        ui.label(RichText::new("CatCut").strong().size(18.0));
        // Versión de Cargo.toml: la única fuente; los tags de release deben coincidir (vX.Y.Z).
        ui.weak(concat!("v", env!("CARGO_PKG_VERSION")));
        ui.separator();
        if ui.button((icons::img(icons::folder_open(), 16.0), RichText::new(tr!("top.open_file")).size(15.0))).clicked() {
            self.pick_file(ctx);
        }
        if let Some(s) = &self.session {
            let kind = s.info.kind.label();
            // Se reserva el ancho del tipo de archivo para que el nombre no lo tape.
            let spacing = ui.spacing().item_spacing.x;
            let font = egui::TextStyle::Body.resolve(ui.style());
            let kind_w = ui.ctx().fonts_mut(|f| f.layout_no_wrap(kind.to_string(), font, Color32::WHITE).size().x);
            let max_w = (ui.available_width() - kind_w - 2.0 * spacing).max(0.0);
            let name = s.info.file_name();
            ui.scope(|ui| {
                ui.set_max_width(max_w);
                ui.add(egui::Label::new(RichText::new(name.clone()).strong()).truncate()).on_hover_text(name);
            });
            ui.label(RichText::new(kind).color(COLOR_A_B));
        } else {
            ui.add(egui::Label::new(RichText::new(tr!("top.or_drop")).weak()).truncate());
        }
    }

    /// Ventana de la actualización: versiones, novedades y descarga. Cierra la app al terminar.
    fn update_dialog(&mut self, ctx: &egui::Context) {
        let state = self.updater.state();
        if state == update::State::Restart {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !self.updater.dialog_open {
            return;
        }
        let Some(release) = self.updater.offered() else {
            self.updater.dialog_open = false;
            return;
        };
        let exporting = self.session.as_ref().is_some_and(|s| s.job.is_some());
        let modal = egui::Modal::new(egui::Id::unique("update_dialog")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(tr!("update.title"));
            ui.add_space(4.0);
            ui.label(tr!("update.versions", current = update::current_version(), latest = release.version));
            if !release.notes.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(tr!("update.notes")).strong());
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                        egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.updater.notes_cache, &release.notes);
                    });
                });
            }
            ui.add_space(8.0);
            match &state {
                update::State::Downloading { done, total, .. } => {
                    ui.label(tr!("update.downloading"));
                    let frac = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                    ui.add(egui::ProgressBar::new(frac).text(format!("{} / {}", fmt_bytes(*done), fmt_bytes(*total))));
                    ui.add_space(6.0);
                    if ui.button(tr!("common.cancel")).clicked() {
                        self.updater.cancel();
                    }
                }
                _ => {
                    if let update::State::Failed { error, .. } = &state {
                        ui.label(RichText::new(tr!("update.failed", error = error)).color(Color32::from_rgb(255, 110, 110)));
                        ui.add_space(4.0);
                    }
                    if !update::can_self_update() {
                        ui.weak(tr!("update.dev_build"));
                    } else if exporting {
                        ui.label(RichText::new(tr!("update.busy")).color(ORANGE));
                    } else {
                        ui.weak(tr!("update.restart_note"));
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let can = update::can_self_update() && !exporting;
                        let install = egui::Button::new(RichText::new(tr!("update.install")).strong().color(Color32::BLACK)).fill(COLOR_A_B);
                        if ui.add_enabled(can, install).clicked() {
                            self.updater.install(ctx, release.clone());
                        }
                        if ui.button(tr!("update.open_page")).clicked() {
                            update::open_page(&release.page);
                        }
                        if ui.button(tr!("update.later")).clicked() {
                            self.updater.dismissed = true;
                            self.updater.dialog_open = false;
                        }
                    });
                }
            }
        });
        // Clic fuera o Escape: se cierra la ventana (la descarga sigue y el botón queda arriba).
        if modal.should_close() {
            self.updater.dialog_open = false;
        }
    }

    /// Lista de idiomas (los incluidos y los `.lang` de la carpeta `lang` junto al ejecutable).
    fn language_picker(&mut self, ui: &mut egui::Ui) {
        let current = crate::i18n::current();
        let mut chosen = None;
        egui::ComboBox::from_id_salt("language")
            .selected_text(current.name.as_str())
            .show_ui(ui, |ui| {
                for lang in crate::i18n::languages() {
                    if ui.selectable_label(lang.code == current.code, lang.name.as_str()).clicked() {
                        chosen = Some(lang.code.clone());
                    }
                }
            })
            .response
            .on_hover_text(tr!("top.language"));
        let Some(code) = chosen.filter(|c| *c != current.code) else { return };
        crate::i18n::set(&code);
        self.config.language = Some(code);
        config::save(&self.config);
        // El preset aplicado se guarda por nombre: se traduce para que siga resaltado.
        if let Some(s) = &mut self.session {
            let (kind, now) = (s.info.kind, s.snapshot());
            if let Some((name, data)) = &mut s.preset_applied {
                if let Some(p) = presets::builtins().into_iter().find(|p| p.kind == kind && p.data == *data && *data == now) {
                    *name = p.name;
                }
            }
        }
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let Some(s) = &mut self.session else { return };
        let ps = &mut self.presets;
        let adv = self.config.advanced;
        egui::ScrollArea::vertical().show(ui, |ui| {
            presets_section(ui, s, ps);

            if adv {
                section(ui, tr!("section.file"));
                info_grid(ui, &s.info);
            }

            if s.is_timed() {
                section(ui, tr!("section.cut"));
                egui::Grid::new("cut").num_columns(3).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label(RichText::new(tr!("cut.start")).color(COLOR_A_B));
                    let r = ui.add_sized([110.0, 22.0], egui::TextEdit::singleline(&mut s.a_text));
                    if r.lost_focus() {
                        match parse_time(&s.a_text) {
                            Some(t) => s.set_a(&ctx, t),
                            None => s.a_text = fmt_time(s.a),
                        }
                    }
                    if ui.button(tr!("cut.set_here_i")).clicked() {
                        s.set_a(&ctx, s.playhead);
                    }
                    ui.end_row();

                    ui.label(RichText::new(tr!("cut.end")).color(COLOR_A_B));
                    let r = ui.add_sized([110.0, 22.0], egui::TextEdit::singleline(&mut s.b_text));
                    if r.lost_focus() {
                        match parse_time(&s.b_text) {
                            Some(t) => s.set_b(&ctx, t),
                            None => s.b_text = fmt_time(s.b),
                        }
                    }
                    if ui.button(tr!("cut.set_here_o")).clicked() {
                        s.set_b(&ctx, s.playhead);
                    }
                    ui.end_row();

                    ui.label(tr!("cut.duration"));
                    ui.label(RichText::new(fmt_time(s.b - s.a)).strong());
                    if ui.button(tr!("cut.reset")).clicked() {
                        s.a = 0.0;
                        s.b = s.info.duration;
                        s.a_text = fmt_time(s.a);
                        s.b_text = fmt_time(s.b);
                    }
                    ui.end_row();
                });

            }
            if adv && s.is_timed() && !s.is_anim() {
                ui.add_space(6.0);
                ui.label(tr!("mode.title"));
                let effective = s.effective_mode();
                let forced = effective != s.mode;
                if ui.add_enabled(!forced, egui::RadioButton::new(effective == CutMode::Fast, tr!("mode.fast"))).clicked() {
                    s.mode = CutMode::Fast;
                }
                ui.indent("fast", |ui| ui.weak(tr!("mode.fast_hint")));
                if ui.radio(effective == CutMode::Precise, tr!("mode.precise")).clicked() {
                    s.mode = CutMode::Precise;
                }
                ui.indent("precise", |ui| ui.weak(tr!("mode.precise_hint")));
                note_slot(ui, 2, forced.then(|| RichText::new(tr!("mode.forced")).color(COLOR_A_B)));
            }

            if s.info.kind == MediaKind::Video {
                output_format_section(ui, s);
            }

            if s.info.kind != MediaKind::Audio {
                frame_section(ui, s, adv);
            }

            compression_section(ui, s, adv);


            if s.info.kind == MediaKind::Image {
                section(ui, tr!("section.convert_to"));
                for f in ImageFormat::ALL {
                    ui.radio_value(&mut s.image_format, f, f.label());
                }
            }

            if !adv {
                return;
            }
            section(ui, tr!("section.command"));
            let commands = builder::build_commands(&s.export_settings());
            let mut text = commands
                .iter()
                .map(|args| format!("ffmpeg {}", args.iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() }).collect::<Vec<_>>().join(" ")))
                .collect::<Vec<_>>()
                .join("\n\n");
            if commands.len() > 1 {
                ui.weak(tr!("command.two_pass"));
            }
            ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).interactive(true));
        });
    }

    fn export_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let Some(s) = &mut self.session else { return };
        ui.add_space(4.0);
        // Primero la parte derecha (botón y tamaño); la ruta ocupa solo lo que sobre y se recorta con "…".
        let mut change_right = None;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                Self::export_actions(s, ui, &ctx);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    change_right = Some(Self::export_destination(s, ui));
                });
            });
        });
        Self::export_result_row(s, ui, change_right);
    }

    /// "Guardar como: <ruta>" con la ruta recortada con "…" si no cabe, más el botón para cambiarla.
    /// Devuelve el borde derecho del botón "Cambiar…", para alinear con él la fila del resultado.
    fn export_destination(s: &mut Session, ui: &mut egui::Ui) -> f32 {
        let out = s.output_path();
        let full = out.display().to_string();
        let will_replace = out.exists() && s.job.is_none();
        ui.label(tr!("export.save_as"));
        // Reservar el ancho de lo que va después de la ruta para que nunca quede tapado.
        let spacing = ui.spacing().item_spacing.x;
        let measure = |ui: &egui::Ui, text: String, style: egui::TextStyle| {
            let font = style.resolve(ui.style());
            ui.ctx().fonts_mut(|f| f.layout_no_wrap(text, font, Color32::WHITE).size().x)
        };
        let mut reserve = measure(ui, tr!("export.change").to_string(), egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.x + spacing;
        if will_replace {
            reserve += measure(ui, tr!("export.will_replace").to_string(), egui::TextStyle::Body) + spacing;
        }
        let max_w = (ui.available_width() - reserve - spacing).max(0.0);
        ui.scope(|ui| {
            ui.set_max_width(max_w);
            ui.add(egui::Label::new(RichText::new(full.clone()).monospace()).truncate()).on_hover_text(full);
        });
        if will_replace {
            ui.label(RichText::new(tr!("export.will_replace")).color(ORANGE));
        }
        let change = ui.add_enabled(s.job.is_none(), egui::Button::new(tr!("export.change")));
        let change_right = change.rect.right();
        if change.clicked() {
            let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if let Some(p) = rfd::FileDialog::new().set_directory(&s.out_dir).set_file_name(name).save_file() {
                if let Some(dir) = p.parent() {
                    s.out_dir = dir.to_path_buf();
                }
                if let Some(stem) = p.file_stem() {
                    s.out_stem = stem.to_string_lossy().into_owned();
                }
                let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                match s.info.kind {
                    MediaKind::Image => {
                        if let Some(f) = ImageFormat::from_ext(&ext) {
                            s.image_format = f;
                        }
                    }
                    // Escribir .gif o .webp en el diálogo elige ese formato animado.
                    MediaKind::Video => match ext.as_str() {
                        "gif" => s.set_anim_out(Some(AnimFormat::Gif)),
                        "webp" => s.set_anim_out(Some(AnimFormat::Webp)),
                        "" => {}
                        _ => s.set_anim_out(None),
                    },
                    MediaKind::Audio => {}
                }
            }
        }
        change_right
    }

    /// Parte derecha de la barra (en un layout derecha-a-izquierda): exportar + tamaño, o progreso + cancelar.
    fn export_actions(s: &mut Session, ui: &mut egui::Ui, ctx: &egui::Context) {
        if s.job.is_some() {
            if ui.button(tr!("common.cancel")).clicked() {
                if let Some(job) = &s.job {
                    job.cancel();
                }
            }
            ui.add(egui::ProgressBar::new(s.progress).show_percentage().desired_width(220.0));
        } else {
            let label = match (s.info.kind, s.anim_out) {
                (MediaKind::Image, _) => tr!("export.convert"),
                (_, Some(AnimFormat::Gif)) => tr!("export.create_gif"),
                (_, Some(AnimFormat::Webp)) => tr!("export.create_webp"),
                _ => tr!("export.export"),
            };
            let size_text = match s.size_info() {
                SizeInfo::Approx(b) => Some(tr!("export.size_estimate", size = fmt_bytes(b))),
                SizeInfo::Target(mb) => Some(tr!("export.size_target", mb = format!("{mb:.1}"))),
                SizeInfo::Calculating => Some(tr!("export.size_calculating").to_string()),
                SizeInfo::Unknown => None,
            };
            let button = egui::Button::new(RichText::new(label).size(16.0).strong().color(Color32::BLACK))
                .fill(COLOR_A_B)
                .min_size(egui::vec2(130.0, 32.0));
            if ui.add(button).clicked() {
                s.start_export(ctx);
            }
            if let Some(t) = size_text {
                ui.label(RichText::new(t).strong());
            }
        }
    }

    /// `align_right`: borde derecho del botón "Cambiar…"; "Mostrar en carpeta" termina en el mismo lugar.
    fn export_result_row(s: &mut Session, ui: &mut egui::Ui, align_right: Option<f32>) {
        // La fila del resultado siempre ocupa su lugar, para que el preview no cambie de tamaño al exportar.
        ui.horizontal(|ui| {
            ui.set_min_height(ui.spacing().interact_size.y);
            match &s.result {
                Some(Ok(path)) => {
                    let path = path.clone();
                    let size = std::fs::metadata(&path).map(|m| fmt_bytes(m.len())).unwrap_or_default();
                    let text = tr!("export.done", path = path.display(), size = size);
                    // El texto ocupa el ancho fijo hasta el botón (recortado con "…"), así el botón queda bajo "Cambiar…".
                    let spacing = ui.spacing().item_spacing.x;
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    let button_w = ui.ctx().fonts_mut(|f| f.layout_no_wrap(tr!("export.show_in_folder").to_string(), font, Color32::WHITE).size().x)
                        + 2.0 * ui.spacing().button_padding.x;
                    let right = align_right.unwrap_or(ui.max_rect().right()).min(ui.max_rect().right());
                    let text_w = (right - ui.cursor().left() - button_w - spacing).max(0.0);
                    ui.allocate_ui_with_layout(egui::vec2(text_w, ui.spacing().interact_size.y), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_width(text_w);
                        ui.add(egui::Label::new(RichText::new(text).color(Color32::from_rgb(120, 220, 140))).truncate())
                            .on_hover_text(path.display().to_string());
                    });
                    if ui.button(tr!("export.show_in_folder")).clicked() {
                        reveal_in_folder(&path);
                    }
                }
                Some(Err(msg)) => {
                    ui.add(egui::Label::new(RichText::new(msg).color(Color32::from_rgb(255, 110, 110))).truncate());
                }
                None => {}
            }
        });
        ui.add_space(4.0);
    }

    fn timeline_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let playing = self.session.as_ref().is_some_and(Session::is_playing);
        let mut action_play = false;
        let mut action_cut = false;
        {
            let Some(s) = &mut self.session else { return };
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let (icon, text) = if playing { (icons::pause(), tr!("player.pause")) } else { (icons::play(), tr!("player.play")) };
                if ui.button((icons::img(icon, 16.0), RichText::new(text).size(15.0))).on_hover_text(tr!("player.space")).clicked() {
                    action_play = true;
                }
                let cut = (icons::tinted(icons::play_range(), 16.0, COLOR_A_B), RichText::new(tr!("player.play_cut")).size(15.0).color(COLOR_A_B));
                if ui.button(cut).clicked() {
                    action_cut = true;
                }
                ui.checkbox(&mut s.loop_ab, tr!("player.loop"));
                ui.separator();
                if ui.button(icons::img(icons::skip_start(), 16.0)).on_hover_text(tr!("player.go_a")).clicked() {
                    s.seek(&ctx, s.a);
                }
                if ui.button(icons::img(icons::step_back(), 16.0)).on_hover_text(tr!("player.prev_frame")).clicked() {
                    s.step(&ctx, -s.info.frame_step());
                }
                if ui.button(icons::img(icons::step_forward(), 16.0)).on_hover_text(tr!("player.next_frame")).clicked() {
                    s.step(&ctx, s.info.frame_step());
                }
                if ui.button(icons::img(icons::skip_end(), 16.0)).on_hover_text(tr!("player.go_b")).clicked() {
                    s.seek(&ctx, s.b);
                }
                ui.separator();
                ui.label(RichText::new(format!("{} / {}", fmt_time(s.playhead), fmt_time(s.info.duration))).monospace().size(15.0));
            });
            ui.add_space(4.0);
            let view = TimelineView {
                duration: s.info.duration,
                a: s.a,
                b: s.b,
                playhead: s.playhead,
                thumbs: &s.thumbs,
                wave: s.wave.as_ref(),
            };
            let mut drag = s.drag;
            let event = timeline::show(ui, &view, &mut drag);
            s.drag = drag;
            match event {
                Some(TimelineEvent::Seek(t)) => s.seek(&ctx, t),
                Some(TimelineEvent::SetA(t)) => s.set_a(&ctx, t),
                Some(TimelineEvent::SetB(t)) => s.set_b(&ctx, t),
                None => {}
            }
            ui.weak(tr!("timeline.help"));
            if !s.info.audio.is_empty() {
                ui.separator();
                let before = s.mix.clone();
                // Con GIF/WebP el mezclador sigue en su sitio (desactivado) para que el preview no cambie de tamaño.
                let anim = s.is_anim();
                ui.add_enabled_ui(!anim, |ui| mixer(ui, s));
                let note = if anim {
                    Some(RichText::new(tr!("mixer.anim_no_audio")).color(COLOR_A_B))
                } else if s.mix.included_count() == 0 && s.info.kind == MediaKind::Video {
                    Some(RichText::new(tr!("mixer.no_tracks_video")).color(COLOR_A_B))
                } else {
                    None
                };
                note_slot(ui, 1, note);
                if s.mix != before {
                    s.mix_dirty = true;
                }
            }
            ui.add_space(4.0);
        }
        if action_play || action_cut {
            self.audio_out();
            let audio = self.audio_out.as_ref().and_then(|a| a.as_ref());
            if let Some(s) = &mut self.session {
                if action_play {
                    s.toggle_play(&ctx, audio);
                } else {
                    s.play_cut(&ctx, audio);
                }
            }
        }
    }

    fn preview_area(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0, Color32::from_gray(12));
        let Some(s) = &mut self.session else { return };
        if s.info.kind == MediaKind::Audio {
            let color = Color32::from_gray(150);
            let icon_rect = egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, 28.0), egui::vec2(56.0, 56.0));
            icons::tinted(icons::music(), 56.0, color).paint_at(ui, icon_rect);
            painter.text(rect.center() + egui::vec2(0.0, 26.0), egui::Align2::CENTER_CENTER, tr!("preview.audio_file"), egui::FontId::proportional(24.0), color);
            return;
        }
        let Some(tex) = &s.frame else {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, tr!("preview.loading"), egui::FontId::proportional(20.0), Color32::GRAY);
            return;
        };
        // Se encaja según el tamaño real del original para que el recuadro coincida con la imagen.
        let size = if s.src_size.0 > 0 { egui::vec2(s.src_size.0 as f32, s.src_size.1 as f32) } else { tex.resolution_vec2() };
        let scale = ((rect.width() - 24.0) / size.x).min((rect.height() - 24.0) / size.y).max(0.01);
        let draw = egui::Rect::from_center_size(rect.center(), size * scale);
        painter.image(tex.id(), draw, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
        if s.crop_on {
            crop_overlay(ui, s, draw);
        }
    }

    /// FFmpeg ya está disponible: se cierra la bienvenida y se abre el archivo pendiente, si lo hay.
    fn finish_setup(&mut self, ctx: &egui::Context) {
        self.setup = None;
        self.error = None;
        if let Some(path) = self.pending_open.take() {
            self.open(ctx, &path);
        }
    }

    /// "Ya tengo FFmpeg": elegir la carpeta (o su subcarpeta bin) que tiene ffmpeg y ffprobe.
    fn pick_ffmpeg_dir(&mut self, ctx: &egui::Context) {
        let Some(dir) = rfd::FileDialog::new().set_title(tr!("setup.pick_dir_title")).pick_folder() else { return };
        let Some(dir) = [dir.clone(), dir.join("bin")].into_iter().find(|d| ffmpeg::has_tools(d)) else {
            self.error = Some(tr!("setup.dir_missing", ffmpeg = ffmpeg::FFMPEG, ffprobe = ffmpeg::FFPROBE));
            return;
        };
        self.config.ffmpeg_dir = Some(dir.clone());
        config::save(&self.config);
        ffmpeg::set_custom_dir(Some(dir));
        if ffmpeg::tools().is_some() {
            self.finish_setup(ctx);
        }
    }

    fn setup_screen(&mut self, ui: &mut egui::Ui) {
        enum Action {
            Download(setup::Manifest, setup::Package),
            Cancel,
            Retry,
            PickDir,
        }
        let ctx = ui.ctx().clone();
        let Some(st) = &self.setup else { return };
        let phase = st.phase();
        if matches!(phase, Phase::Done) {
            self.finish_setup(&ctx);
            return;
        }
        let manifest = match &phase {
            Phase::Ready { manifest, .. } => Some(manifest.clone()),
            _ => st.manifest.clone(),
        };
        let platform = setup::platform_label();
        let mut action = None;
        let width = 460.0;
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.2);
            ui.add(icons::img(icons::download(), 48.0));
            ui.add_space(8.0);
            ui.label(RichText::new(tr!("setup.title")).size(26.0));
            ui.add_space(6.0);
            ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(tr!("setup.intro"));
                });
            });
            ui.add_space(18.0);
            // Alto fijo para que la pantalla no salte al cambiar de estado.
            ui.allocate_ui(egui::vec2(width, 84.0), |ui| {
                ui.set_min_size(egui::vec2(width, 84.0));
                ui.vertical_centered(|ui| match &phase {
                    Phase::Checking => {
                        ui.horizontal(|ui| {
                            ui.add_space((width - 260.0) / 2.0);
                            ui.spinner();
                            ui.label(tr!("setup.checking", platform = platform));
                        });
                    }
                    Phase::Ready { manifest, package } => {
                        let text = tr!("setup.download", version = manifest.version, size = fmt_bytes(package.size));
                        let button = egui::Button::new((icons::tinted(icons::download(), 20.0, Color32::BLACK), RichText::new(text).size(18.0).color(Color32::BLACK)))
                            .fill(COLOR_A_B)
                            .min_size(egui::vec2(0.0, 40.0));
                        if ui.add(button).clicked() {
                            action = Some(Action::Download(manifest.clone(), package.clone()));
                        }
                        ui.add_space(4.0);
                        ui.weak(tr!("setup.version_for", platform = platform));
                    }
                    Phase::Downloading { done, total } => {
                        let frac = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                        ui.add(egui::ProgressBar::new(frac).desired_width(width).text(tr!("setup.progress", done = fmt_bytes(*done), total = fmt_bytes(*total))));
                        ui.add_space(6.0);
                        if ui.button(tr!("common.cancel")).clicked() {
                            action = Some(Action::Cancel);
                        }
                    }
                    Phase::Installing => {
                        ui.horizontal(|ui| {
                            ui.add_space((width - 200.0) / 2.0);
                            ui.spinner();
                            ui.label(tr!("setup.installing"));
                        });
                    }
                    Phase::Unsupported => {
                        ui.label(RichText::new(tr!("setup.unsupported", platform = platform)).color(ORANGE));
                        ui.weak(tr!("setup.unsupported_hint"));
                    }
                    Phase::Failed(msg) => {
                        ui.add(egui::Label::new(RichText::new(msg).color(Color32::from_rgb(255, 110, 110))).wrap());
                        ui.add_space(6.0);
                        if ui.button(tr!("setup.retry")).clicked() {
                            action = Some(Action::Retry);
                        }
                    }
                    Phase::Done => {}
                });
            });
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 250.0).max(0.0) / 2.0);
                ui.weak(tr!("setup.have_ffmpeg"));
                let busy = matches!(phase, Phase::Downloading { .. } | Phase::Installing);
                if ui.add_enabled(!busy, egui::Button::new((icons::img(icons::folder_open(), 16.0), tr!("setup.choose_folder")))).clicked() {
                    action = Some(Action::PickDir);
                }
            });
            if let Some(m) = &manifest {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let license = m.license.as_deref().unwrap_or("GPL");
                    ui.add_space((ui.available_width() - 330.0).max(0.0) / 2.0);
                    ui.weak(tr!("setup.license", license = license));
                    if let Some(src) = &m.source {
                        ui.hyperlink_to(tr!("setup.source_code"), src);
                    }
                });
            }
        });
        let Some(action) = action else { return };
        match action {
            Action::Download(m, p) => {
                if let Some(st) = &mut self.setup {
                    st.download(&ctx, m, p);
                }
            }
            Action::Cancel => {
                if let Some(st) = &self.setup {
                    st.cancel();
                }
            }
            Action::Retry => {
                if let Some(st) = &self.setup {
                    st.check(&ctx);
                }
            }
            Action::PickDir => self.pick_ffmpeg_dir(&ctx),
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new(tr!("empty.drop_here")).size(26.0));
            ui.add_space(8.0);
            ui.weak(tr!("empty.formats"));
            ui.add_space(16.0);
            if ui.button((icons::img(icons::folder_open(), 20.0), RichText::new(tr!("top.open_file")).size(18.0))).clicked() {
                self.pick_file(&ctx);
            }
        });
    }
}

/// Sección "Tamaño y encuadre": resolución de salida y recorte del encuadre.
fn frame_section(ui: &mut egui::Ui, s: &mut Session, adv: bool) {
    section(ui, tr!("section.frame"));
    let (cw, ch) = s.cropped_size();
    let is_image = s.info.kind == MediaKind::Image;

    ui.label(tr!("frame.output_res"));
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut s.resolution, Resolution::Original, tr!("frame.original"));
        if is_image {
            for p in geometry::IMAGE_PERCENTS {
                ui.selectable_value(&mut s.resolution, Resolution::Percent(p), format!("{p} %"));
            }
        } else {
            for p in geometry::VIDEO_PRESETS.into_iter().filter(|&p| p < cw.min(ch)) {
                ui.selectable_value(&mut s.resolution, Resolution::Short(p), format!("{p}p"));
            }
        }
        let custom_on = matches!(s.resolution, Resolution::Custom(..));
        if ui.selectable_label(custom_on, tr!("frame.custom")).clicked() && !custom_on {
            s.custom = s.output_size();
            s.resolution = Resolution::Custom(s.custom.0, s.custom.1);
        }
    });
    // Un preset más grande que el encuadre ya no tiene sentido tras recortar.
    if let Resolution::Short(p) = s.resolution {
        if p >= cw.min(ch) {
            s.resolution = Resolution::Original;
        }
    }
    if let Resolution::Custom(..) = s.resolution {
        ui.horizontal(|ui| {
            let (mut w, mut h) = s.custom;
            let rw = ui.add(egui::DragValue::new(&mut w).range(16..=8192).suffix(" px"));
            ui.label("×");
            let rh = ui.add(egui::DragValue::new(&mut h).range(16..=8192).suffix(" px"));
            ui.checkbox(&mut s.lock_custom, tr!("frame.keep_ratio"));
            let ratio = cw as f64 / ch.max(1) as f64;
            if s.lock_custom && rw.changed() {
                h = ((w as f64 / ratio).round() as u32).max(16);
            } else if s.lock_custom && rh.changed() {
                w = ((h as f64 * ratio).round() as u32).max(16);
            }
            s.custom = (w, h);
            s.resolution = Resolution::Custom(w, h);
        });
    }
    let (ow, oh) = s.output_size();
    let mut summary = tr!("frame.output", w = ow, h = oh);
    if (ow, oh) != s.src_size {
        summary += &format!("  {}", tr!("frame.original_size", w = s.src_size.0, h = s.src_size.1));
    }
    ui.label(RichText::new(summary).strong());
    // Solo la resolución personalizada puede ampliar o deformar: el aviso tiene su lugar fijo debajo de ella.
    if let Resolution::Custom(..) = s.resolution {
        let ratio_out = ow as f32 / oh.max(1) as f32;
        let ratio_in = cw as f32 / ch.max(1) as f32;
        let warn = if ow > cw || oh > ch {
            Some(tr!("frame.upscale_warn"))
        } else if (ratio_out / ratio_in - 1.0).abs() > 0.02 {
            Some(tr!("frame.ratio_warn"))
        } else {
            None
        };
        note_slot(ui, 2, warn.map(|w| RichText::new(w).color(ORANGE)));
    }

    if !adv {
        // Modo simple: sin controles de encuadre, pero si un preset recortó la imagen se avisa y se puede quitar.
        if s.crop_on {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr!("frame.cropped", aspect = s.aspect.label())).color(COLOR_A_B));
                if ui.small_button(tr!("frame.remove_crop")).clicked() {
                    s.reset_crop();
                }
            });
            ui.weak(tr!("frame.drag_to_move"));
        }
        return;
    }

    ui.add_space(8.0);
    let was_on = s.crop_on;
    ui.checkbox(&mut s.crop_on, tr!("frame.crop"));
    if s.crop_on && !was_on && s.aspect != Aspect::Free {
        s.set_aspect(s.aspect);
    }
    if !s.crop_on {
        ui.indent("crop_off", |ui| ui.weak(tr!("frame.crop_off_hint")));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for a in Aspect::ALL {
            if ui.selectable_label(s.aspect == a, a.label()).on_hover_text(a.hint()).clicked() {
                s.set_aspect(a);
            }
        }
    });
    let (bw, bh) = (s.src_size.0 as f32, s.src_size.1 as f32);
    ui.horizontal(|ui| {
        ui.checkbox(&mut s.snap, tr!("frame.snap"))
            .on_hover_text(tr!("frame.snap_hint"));
        if ui.button(tr!("frame.center")).on_hover_text(tr!("frame.center_hint")).clicked() {
            s.crop = geometry::centered(s.crop, bw, bh);
        }
    });
    let ratio = s.aspect.ratio(bw, bh);
    egui::Grid::new("crop_fields").num_columns(4).spacing([6.0, 4.0]).show(ui, |ui| {
        let c = &mut s.crop;
        ui.label("X");
        ui.add(egui::DragValue::new(&mut c.x).range(0.0..=bw - c.w).speed(2.0).fixed_decimals(0));
        ui.label("Y");
        ui.add(egui::DragValue::new(&mut c.y).range(0.0..=bh - c.h).speed(2.0).fixed_decimals(0));
        ui.end_row();
        ui.label(tr!("frame.width"));
        let rw = ui.add(egui::DragValue::new(&mut c.w).range(geometry::MIN_SIDE..=bw - c.x).speed(2.0).fixed_decimals(0));
        ui.label(tr!("frame.height"));
        let rh = ui.add(egui::DragValue::new(&mut c.h).range(geometry::MIN_SIDE..=bh - c.y).speed(2.0).fixed_decimals(0));
        ui.end_row();
        if let Some(r) = ratio {
            if rw.changed() {
                c.h = (c.w / r).min(bh - c.y);
                c.w = c.h * r;
            } else if rh.changed() {
                c.w = (c.h * r).min(bw - c.x);
                c.h = c.w / r;
            }
        }
    });
    ui.weak(tr!("frame.crop_help"));
    if ui.button(tr!("frame.remove_crop")).clicked() {
        s.reset_crop();
    }
}

/// Mezclador bajo la línea de tiempo: una fila por pista con volumen, silenciar y canales.
fn mixer(ui: &mut egui::Ui, s: &mut Session) {
    let n = s.info.audio.len();
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!("mixer.title")).strong());
        if n > 1 {
            ui.checkbox(&mut s.mix.merge, tr!("mixer.merge"))
                .on_hover_text(tr!("mixer.merge_hint"));
        }
        if !s.mix.is_identity() && ui.button(tr!("mixer.reset")).clicked() {
            s.mix = AudioMix::from_tracks(&s.info.audio);
        }
    });
    egui::Grid::new("mixer").num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
        for i in 0..n {
            let info = &s.info.audio[i];
            let m = &mut s.mix.tracks[i];
            // Nombre corto en la fila; el detalle técnico, al pasar el ratón.
            let mut label = tr!("mixer.track", n = i + 1);
            if let Some(name) = info.title.as_ref().or(info.language.as_ref()) {
                label += &format!(" «{name}»");
            }
            let mut desc = format!("{} · {}", info.codec.to_uppercase(), info.channels_label());
            if info.sample_rate > 0 {
                desc += &format!(" · {} kHz", info.sample_rate / 1000);
            }
            ui.checkbox(&mut m.include, label)
                .on_hover_text(format!("{desc}\n{}", tr!("mixer.uncheck_hint")));
            ui.add_enabled_ui(m.include, |ui| {
                let icon = if m.muted { icons::volume_off() } else { icons::volume() };
                ui.toggle_value(&mut m.muted, icons::img(icon, 16.0))
                    .on_hover_text(if m.muted { tr!("mixer.muted") } else { tr!("mixer.mute") });
            });
            ui.add_enabled_ui(m.include && !m.muted, |ui| {
                ui.spacing_mut().slider_width = 110.0;
                let mut pct = m.volume * 100.0;
                ui.add(egui::Slider::new(&mut pct, 0.0..=200.0).suffix(" %").fixed_decimals(0))
                    .on_hover_text(tr!("mixer.volume_hint"));
                m.volume = pct / 100.0;
            });
            ui.add_enabled_ui(m.include && !m.muted, |ui| {
                ui.horizontal(|ui| {
                    if m.channel_gains.len() > 1 {
                        ui.spacing_mut().slider_width = 60.0;
                        let names = mix::channel_names(&m.layout, m.channel_gains.len());
                        for (g, name) in m.channel_gains.iter_mut().zip(names) {
                            ui.weak(name);
                            let mut pct = *g * 100.0;
                            ui.add(egui::Slider::new(&mut pct, 0.0..=200.0).suffix(" %").fixed_decimals(0));
                            *g = pct / 100.0;
                        }
                    }
                });
            });
            ui.end_row();
        }
    });
}

/// Fila de presets: predefinidos y propios del tipo de archivo abierto, y guardar los ajustes actuales.
fn presets_section(ui: &mut egui::Ui, s: &mut Session, ps: &mut PresetState) {
    section(ui, tr!("section.presets"));
    let kind = s.info.kind;
    let active = s.active_preset().map(str::to_owned);
    let mut apply: Option<(String, PresetData)> = None;
    let mut delete: Option<usize> = None;
    let busy = s.job.is_some();
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal_wrapped(|ui| {
            for p in presets::builtins().iter().filter(|p| p.kind == kind) {
                if ui.selectable_label(active.as_deref() == Some(&p.name), &p.name).on_hover_text(p.hint).clicked() {
                    apply = Some((p.name.clone(), p.data.clone()));
                }
            }
        });
        let mine: Vec<(usize, &Preset)> = ps.user.iter().enumerate().filter(|(_, p)| p.kind == kind).collect();
        if !mine.is_empty() {
            ui.label(tr!("presets.mine"));
            ui.horizontal_wrapped(|ui| {
                for (i, p) in mine {
                    let on = active.as_deref() == Some(&p.name);
                    if ui.selectable_label(on, &p.name).clicked() {
                        apply = Some((p.name.clone(), p.data.clone()));
                    }
                    if ui.small_button(icons::img(icons::close(), 10.0)).on_hover_text(tr!("presets.delete", name = p.name)).clicked() {
                        delete = Some(i);
                    }
                    ui.add_space(6.0);
                }
            });
        }
        match &mut ps.naming {
            None => {
                if ui.button((icons::img(icons::plus(), 12.0), tr!("presets.save_current"))).clicked() {
                    ps.naming = Some(String::new());
                    ps.focus_name = true;
                    ps.message = None;
                }
            }
            Some(name) => {
                let mut done = None;
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(name).hint_text(tr!("presets.name_hint")).desired_width(160.0));
                    if std::mem::take(&mut ps.focus_name) {
                        r.request_focus();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ok = !name.trim().is_empty();
                    if ui.add_enabled(ok, egui::Button::new(tr!("common.save"))).clicked() || (enter && ok) {
                        done = Some(true);
                    }
                    if ui.button(tr!("common.cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        done = Some(false);
                    }
                });
                ui.weak(tr!("presets.save_help"));
                if let Some(save) = done {
                    if save {
                        let name = name.trim().to_string();
                        let data = s.snapshot();
                        let replaced = ps.user.iter().position(|p| p.kind == kind && p.name == name);
                        let preset = Preset { name: name.clone(), kind, builtin: false, hint: "", data: data.clone() };
                        match replaced {
                            Some(i) => ps.user[i] = preset,
                            None => ps.user.push(preset),
                        }
                        ps.message = Some(presets::save_user(&ps.user).map(|_| {
                            if replaced.is_some() { tr!("presets.updated", name = name) } else { tr!("presets.saved", name = name) }
                        }));
                        s.preset_applied = Some((name, data));
                    }
                    ps.naming = None;
                }
            }
        }
    });
    if let Some(i) = delete {
        let p = ps.user.remove(i);
        ps.message = Some(presets::save_user(&ps.user).map(|_| tr!("presets.deleted", name = p.name)));
    }
    if let Some((name, data)) = apply {
        s.apply_preset(&name, &data);
        ps.message = None;
    }
    let note = match &ps.message {
        Some(Ok(m)) => Some(RichText::new(m.as_str()).weak()),
        Some(Err(e)) => Some(RichText::new(e.as_str()).color(Color32::from_rgb(255, 120, 120))),
        None => None,
    };
    note_slot(ui, 1, note);
}

/// Formato de salida de un video: video normal o imagen animada.
fn output_format_section(ui: &mut egui::Ui, s: &mut Session) {
    section(ui, tr!("section.output_format"));
    let mut out = s.anim_out;
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut out, None, (icons::img(icons::film(), 14.0), tr!("format.video"))).on_hover_text(tr!("format.video_hint"));
        ui.selectable_value(&mut out, Some(AnimFormat::Gif), (icons::img(icons::animation(), 14.0), tr!("format.gif"))).on_hover_text(tr!("format.gif_hint"));
        ui.selectable_value(&mut out, Some(AnimFormat::Webp), (icons::img(icons::animation(), 14.0), tr!("format.webp")))
            .on_hover_text(tr!("format.webp_hint"));
    });
    s.set_anim_out(out);
}

/// Opciones del GIF / WebP animado (ocupan el lugar de la compresión de video).
fn anim_options(ui: &mut egui::Ui, s: &mut Session) {
    let gif = s.anim_out == Some(AnimFormat::Gif);
    section(ui, if gif { tr!("anim.gif_options") } else { tr!("anim.webp_options") });
    note_slot(
        ui,
        2,
        s.anim_auto_res.then(|| RichText::new(tr!("anim.auto_res")).color(COLOR_A_B)),
    );
    let a = &mut s.anim;
    ui.label(tr!("anim.fps"));
    ui.horizontal_wrapped(|ui| {
        for f in builder::ANIM_FPS {
            ui.selectable_value(&mut a.fps, f, format!("{f} fps"));
        }
    });
    ui.weak(tr!("anim.fps_hint"));
    if gif {
        ui.label(tr!("anim.colors"));
        ui.horizontal_wrapped(|ui| {
            for c in builder::GIF_COLORS {
                ui.selectable_value(&mut a.colors, c, c.to_string());
            }
        });
        ui.checkbox(&mut a.dither, tr!("anim.dither"))
            .on_hover_text(tr!("anim.dither_hint"));
    } else {
        ui.add(egui::Slider::new(&mut s.encoding.image_quality, 1..=100).text(tr!("common.quality")));
    }
    ui.checkbox(&mut s.anim.loop_forever, tr!("anim.loop"));

    let secs = s.b - s.a;
    let (w, h) = s.output_size();
    // El tamaño objetivo no se aplica a un GIF, pero si hay uno (p. ej. del preset) se avisa al pasarlo.
    let over_limit = match (s.encoding.target, &s.estimate) {
        (SizeTarget::Megabytes(mb), EstimateState::Done { bytes: Some(b), .. }) if *b as f64 > mb * 1_000_000.0 => Some((mb, *b)),
        _ => None,
    };
    let warn = if let Some((mb, b)) = over_limit {
        Some(tr!("anim.over_limit", size = crate::ffmpeg::fmt_bytes(b), limit = format!("{mb:.0}")))
    } else if secs > 15.0 {
        Some(tr!("anim.long_warn", secs = format!("{secs:.0}")))
    } else if w.min(h) > 720 {
        Some(tr!("anim.res_warn").to_string())
    } else {
        None
    };
    note_slot(ui, 2, warn.map(|w| RichText::new(w).color(ORANGE)));
}

/// Sección "Compresión": calidad o tamaño final, códec, velocidad y audio.
fn compression_section(ui: &mut egui::Ui, s: &mut Session, adv: bool) {
    let before = (s.encoding, s.mode);
    match s.info.kind {
        MediaKind::Video if s.is_anim() => anim_options(ui, s),
        MediaKind::Video => video_compression(ui, s, adv),
        MediaKind::Audio => audio_compression(ui, s),
        MediaKind::Image => image_compression(ui, s),
    }
    // Tocar la compresión implica recomprimir: se pasa al modo preciso.
    if s.encoding != before.0 && s.info.kind != MediaKind::Image {
        s.mode = CutMode::Precise;
    }
}

fn video_compression(ui: &mut egui::Ui, s: &mut Session, adv: bool) {
    section(ui, tr!("section.compression"));
    let fast = s.effective_mode() == CutMode::Fast;
    // En modo rápido no se marca ninguna opción (no se aplican); cualquier clic pasa a recomprimir.
    let mut touched = false;
    let enc = &mut s.encoding;
    let by_size = matches!(enc.target, SizeTarget::Megabytes(_));
    ui.horizontal(|ui| {
        if ui.radio(!fast && !by_size, tr!("comp.by_quality")).clicked() {
            touched = true;
            if by_size {
                enc.target = SizeTarget::Quality(Quality::High);
            }
        }
        if ui.radio(!fast && by_size, tr!("comp.by_size")).clicked() {
            touched = true;
            if !by_size {
                enc.target = SizeTarget::Megabytes(10.0);
            }
        }
    });
    match &mut enc.target {
        SizeTarget::Quality(q) => {
            ui.horizontal_wrapped(|ui| {
                for level in Quality::ALL {
                    if ui.selectable_label(!fast && *q == level, level.label()).on_hover_text(level.hint()).clicked() {
                        *q = level;
                        touched = true;
                    }
                }
            });
        }
        SizeTarget::Megabytes(mb) => {
            ui.horizontal_wrapped(|ui| {
                if ui.add(egui::DragValue::new(mb).range(1.0..=4096.0).speed(0.25).fixed_decimals(1).suffix(" MB")).changed() {
                    touched = true;
                }
                for (v, hint) in [(10.0, tr!("comp.discord_hint")), (25.0, ""), (50.0, ""), (100.0, "")] {
                    let label = if v == 10.0 { "10 MB · Discord".to_string() } else { format!("{v:.0} MB") };
                    let r = ui.selectable_label(!fast && *mb == v, label);
                    let r = if hint.is_empty() { r } else { r.on_hover_text(hint) };
                    if r.clicked() {
                        *mb = v;
                        touched = true;
                    }
                }
            });
        }
    }
    if touched {
        s.mode = CutMode::Precise;
    }
    let fast = s.effective_mode() == CutMode::Fast;
    // Un solo renglón de estado con alto fijo: explica la opción elegida o avisa, sin mover lo de abajo.
    let status = if fast {
        RichText::new(tr!("comp.fast_video")).color(COLOR_A_B)
    } else if let Some(kbps) = s.export_settings().target_video_kbps() {
        let pixels = { let (w, h) = s.output_size(); w as f64 * h as f64 };
        // Menos de ~0,03 bits por píxel y fotograma suele verse muy mal.
        let fps = s.info.video.as_ref().map(|v| v.fps).filter(|f| *f > 0.0).unwrap_or(30.0);
        if (kbps as f64 * 1000.0) / (pixels * fps) < 0.03 {
            RichText::new(tr!("comp.low_bitrate", kbps = kbps)).color(ORANGE)
        } else {
            RichText::new(tr!("comp.two_pass", kbps = kbps)).weak()
        }
    } else if let SizeTarget::Quality(q) = s.encoding.target {
        RichText::new(q.hint()).weak()
    } else {
        RichText::new("")
    };
    note_slot(ui, 3, Some(status));

    if !adv {
        return;
    }
    let enc = &mut s.encoding;
    ui.add_space(4.0);
    ui.label(tr!("comp.codec"));
    for c in [VideoCodec::H264, VideoCodec::H265] {
        ui.radio_value(&mut enc.codec, c, c.label());
    }
    ui.label(tr!("comp.speed"));
    ui.horizontal_wrapped(|ui| {
        for sp in Speed::ALL {
            ui.selectable_value(&mut enc.speed, sp, sp.label());
        }
    });
    let mix_touched = !s.mix.is_identity();
    if !s.info.audio.is_empty() {
        ui.label(tr!("comp.audio"));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut enc.audio, AudioBitrate::Keep, tr!("comp.copy_original")).on_hover_text(tr!("comp.copy_original_hint"));
            for k in builder::AUDIO_KBPS {
                ui.selectable_value(&mut enc.audio, AudioBitrate::Kbps(k), format!("{k} kb/s"));
            }
        });
        note_slot(
            ui,
            2,
            (mix_touched && enc.audio == AudioBitrate::Keep)
                .then(|| RichText::new(tr!("comp.mix_no_copy")).weak()),
        );
    }
}

fn audio_compression(ui: &mut egui::Ui, s: &mut Session) {
    section(ui, tr!("section.audio_compression"));
    let ext = builder::output_ext(&s.info.path, s.info.kind, CutMode::Precise, s.image_format, None);
    if builder::audio_is_lossless(&ext) {
        ui.weak(tr!("comp.lossless", ext = ext.to_uppercase()));
        return;
    }
    note_slot(
        ui,
        2,
        (s.effective_mode() == CutMode::Fast)
            .then(|| RichText::new(tr!("comp.fast_audio")).color(COLOR_A_B)),
    );
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut s.encoding.audio, AudioBitrate::Keep, tr!("comp.auto_high"));
        for k in builder::AUDIO_KBPS {
            ui.selectable_value(&mut s.encoding.audio, AudioBitrate::Kbps(k), format!("{k} kb/s"));
        }
    });
    ui.weak(tr!("comp.audio_hint"));
}

fn image_compression(ui: &mut egui::Ui, s: &mut Session) {
    if !matches!(s.image_format, ImageFormat::Jpg | ImageFormat::Webp) {
        return;
    }
    section(ui, tr!("section.image_quality"));
    ui.add(egui::Slider::new(&mut s.encoding.image_quality, 1..=100).text(tr!("common.quality")));
    ui.weak(tr!("comp.image_hint"));
}

/// Recuadro de recorte sobre el preview, con tiradores en esquinas y bordes.
fn crop_overlay(ui: &mut egui::Ui, s: &mut Session, draw: egui::Rect) {
    use egui::{CursorIcon, Stroke, StrokeKind, pos2, vec2};
    let (bw, bh) = (s.src_size.0 as f32, s.src_size.1 as f32);
    if bw <= 0.0 || bh <= 0.0 {
        return;
    }
    let px = draw.width() / bw; // píxeles de pantalla por píxel del original
    let to_screen = |x: f32, y: f32| pos2(draw.left() + x * px, draw.top() + y * px);
    let to_src = |p: egui::Pos2| pos2((p.x - draw.left()) / px, (p.y - draw.top()) / px);

    let response = ui.interact(draw, ui.scope_id().with("crop_overlay"), egui::Sense::drag());
    let c = s.crop;
    let r = egui::Rect::from_min_max(to_screen(c.x, c.y), to_screen(c.x + c.w, c.y + c.h));
    let handles = [
        (Handle::NW, r.left_top()),
        (Handle::N, r.center_top()),
        (Handle::NE, r.right_top()),
        (Handle::E, r.right_center()),
        (Handle::SE, r.right_bottom()),
        (Handle::S, r.center_bottom()),
        (Handle::SW, r.left_bottom()),
        (Handle::W, r.left_center()),
    ];
    let hit = |p: egui::Pos2| -> Option<Handle> {
        handles
            .iter()
            .filter(|(_, hp)| hp.distance(p) <= 12.0)
            .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
            .map(|(h, _)| *h)
            .or_else(|| r.contains(p).then_some(Handle::Move))
    };
    let cursor_for = |h: Handle| match h {
        Handle::Move => CursorIcon::Grab,
        Handle::N | Handle::S => CursorIcon::ResizeVertical,
        Handle::E | Handle::W => CursorIcon::ResizeHorizontal,
        Handle::NW | Handle::SE => CursorIcon::ResizeNwSe,
        Handle::NE | Handle::SW => CursorIcon::ResizeNeSw,
    };

    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin());
        if let Some(h) = origin.and_then(hit) {
            s.crop_drag = Some((h, s.crop, to_src(origin.unwrap())));
        }
    }
    if let (Some((h, start, origin)), Some(p)) = (s.crop_drag, response.interact_pointer_pos()) {
        let now = to_src(p);
        // Shift: redimensionar libre, sin proporción. Ctrl: redimensionar desde el centro.
        let (free, from_center) = ui.input(|i| (i.modifiers.shift, i.modifiers.ctrl));
        let shift_resize = free && h != Handle::Move;
        if shift_resize {
            // El recuadro deja de tener la proporción elegida: pasa a libre.
            s.aspect = Aspect::Free;
        }
        // Sin Shift se conserva la proporción: la elegida o, en modo libre, la que tenía el recuadro.
        let ratio = if shift_resize { None } else { s.aspect.ratio(bw, bh).or(Some(start.w / start.h)) };
        s.crop = geometry::drag(h, start, now.x - origin.x, now.y - origin.y, ratio, bw, bh, from_center);
        s.snapped = geometry::Snapped::default();
        if h == Handle::Move && s.snap {
            // Atracción de 10 píxeles de pantalla, sea cual sea el zoom del preview.
            (s.crop, s.snapped) = geometry::snap_move(s.crop, bw, bh, 10.0 / px);
        }
        ui.ctx().set_cursor_icon(if h == Handle::Move { CursorIcon::Grabbing } else { cursor_for(h) });
    } else if let Some(h) = response.hover_pos().and_then(hit) {
        ui.ctx().set_cursor_icon(cursor_for(h));
    }
    if response.drag_stopped() {
        s.crop_drag = None;
        s.snapped = geometry::Snapped::default();
    }

    // Dibujo (con el rectángulo ya actualizado)
    let c = s.crop;
    let r = egui::Rect::from_min_max(to_screen(c.x, c.y), to_screen(c.x + c.w, c.y + c.h));
    let painter = ui.painter_at(draw);
    let shade = Color32::from_black_alpha(160);
    painter.rect_filled(egui::Rect::from_min_max(draw.min, pos2(draw.right(), r.top())), 0, shade);
    painter.rect_filled(egui::Rect::from_min_max(pos2(draw.left(), r.bottom()), draw.max), 0, shade);
    painter.rect_filled(egui::Rect::from_min_max(pos2(draw.left(), r.top()), pos2(r.left(), r.bottom())), 0, shade);
    painter.rect_filled(egui::Rect::from_min_max(pos2(r.right(), r.top()), pos2(draw.right(), r.bottom())), 0, shade);
    let thirds = Stroke::new(1.0, Color32::from_white_alpha(60));
    for i in 1..3 {
        let f = i as f32 / 3.0;
        painter.line_segment([pos2(r.left() + r.width() * f, r.top()), pos2(r.left() + r.width() * f, r.bottom())], thirds);
        painter.line_segment([pos2(r.left(), r.top() + r.height() * f), pos2(r.right(), r.top() + r.height() * f)], thirds);
    }
    painter.rect_stroke(r, 0, Stroke::new(1.5, COLOR_A_B), StrokeKind::Middle);
    // Guías del imán: ejes centrales de la imagen mientras el recuadro está pegado a ellos.
    let guide = Stroke::new(1.5, Color32::from_rgb(80, 220, 255));
    if s.snapped.center_x {
        painter.line_segment([pos2(draw.center().x, draw.top()), pos2(draw.center().x, draw.bottom())], guide);
    }
    if s.snapped.center_y {
        painter.line_segment([pos2(draw.left(), draw.center().y), pos2(draw.right(), draw.center().y)], guide);
    }
    for (h, p) in [
        (Handle::NW, r.left_top()),
        (Handle::N, r.center_top()),
        (Handle::NE, r.right_top()),
        (Handle::E, r.right_center()),
        (Handle::SE, r.right_bottom()),
        (Handle::S, r.center_bottom()),
        (Handle::SW, r.left_bottom()),
        (Handle::W, r.left_center()),
    ] {
        let size = if matches!(h, Handle::N | Handle::S | Handle::E | Handle::W) { vec2(8.0, 8.0) } else { vec2(11.0, 11.0) };
        let hr = egui::Rect::from_center_size(p, size);
        painter.rect_filled(hr, 2, COLOR_A_B);
        painter.rect_stroke(hr, 2, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
    }
    let (_, _, w, h) = c.to_even(s.src_size.0, s.src_size.1);
    let label_pos = pos2(r.left() + 6.0, (r.top() + 6.0).min(r.bottom() - 20.0));
    let text = format!("{w} × {h}");
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::BLACK);
    let bg = egui::Rect::from_min_size(label_pos, galley.size() + vec2(8.0, 4.0));
    painter.rect_filled(bg, 3, COLOR_A_B);
    painter.galley(label_pos + vec2(4.0, 2.0), galley, Color32::BLACK);
}

const ORANGE: Color32 = Color32::from_rgb(255, 170, 60);

/// Espacio de alto fijo para un aviso: ocupa siempre `lines` renglones, haya aviso o no,
/// para que al aparecer o desaparecer no se mueva nada de lo que está debajo.
fn note_slot(ui: &mut egui::Ui, lines: usize, note: Option<RichText>) {
    let height = ui.text_style_height(&egui::TextStyle::Body) * lines as f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    if let Some(text) = note {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child.add(egui::Label::new(text).wrap());
    }
}

/// Botón "Actualización disponible" con un brillo que recorre el borde, para que se note.
fn update_button(ui: &mut egui::Ui, version: &str) -> egui::Response {
    let text = RichText::new(tr!("update.available")).strong().color(COLOR_A_B);
    let button = egui::Button::new((icons::tinted(icons::download(), 14.0, COLOR_A_B), text)).corner_radius(4.0);
    // egui ajusta el margen del botón según el grosor del borde y la "expansión" de cada estado
    // (normal, mouse encima, pulsado). Con los mismos valores en los tres, el botón no cambia de
    // tamaño y el brillo queda siempre sobre su contorno; solo el fondo se aclara al pasar el mouse.
    let response = ui
        .scope(|ui| {
            let w = &mut ui.visuals_mut().widgets;
            for (v, fill) in [(&mut w.inactive, 0.12), (&mut w.hovered, 0.22), (&mut w.active, 0.30)] {
                v.expansion = 0.0;
                v.bg_stroke = egui::Stroke::new(1.0, COLOR_A_B.gamma_multiply(0.35));
                v.weak_bg_fill = COLOR_A_B.gamma_multiply(fill);
                v.bg_fill = v.weak_bg_fill;
            }
            ui.add(button)
        })
        .inner
        .on_hover_text(tr!("update.available_hint", version = version));

    // Tramo brillante que da la vuelta al borde (una vuelta cada 2 s), con la cola desvaneciéndose.
    let rect = response.rect.shrink(0.5);
    let perimeter = 2.0 * (rect.width() + rect.height());
    let point_at = |d: f32| -> egui::Pos2 {
        let d = d.rem_euclid(perimeter);
        let (w, h) = (rect.width(), rect.height());
        if d < w {
            egui::pos2(rect.left() + d, rect.top())
        } else if d < w + h {
            egui::pos2(rect.right(), rect.top() + d - w)
        } else if d < 2.0 * w + h {
            egui::pos2(rect.right() - (d - w - h), rect.bottom())
        } else {
            egui::pos2(rect.left(), rect.bottom() - (d - 2.0 * w - h))
        }
    };
    let time = ui.input(|i| i.time) as f32;
    let head = (time / 2.0).fract() * perimeter;
    let tail = perimeter * 0.35;
    const STEPS: usize = 40;
    let painter = ui.painter();
    for i in 0..STEPS {
        let t0 = i as f32 / STEPS as f32;
        let t1 = (i + 1) as f32 / STEPS as f32;
        let a = point_at(head - tail * (1.0 - t0));
        let b = point_at(head - tail * (1.0 - t1));
        // Un segmento que cruza una esquina se parte en dos para no cortarla en diagonal.
        let corner = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()]
            .into_iter()
            .find(|c| (a.x == c.x || a.y == c.y) && (b.x == c.x || b.y == c.y) && a.x != b.x && a.y != b.y);
        let color = COLOR_A_B.gamma_multiply(t1 * t1);
        let stroke = egui::Stroke::new(2.0, color);
        match corner {
            Some(c) => {
                painter.line_segment([a, c], stroke);
                painter.line_segment([c, b], stroke);
            }
            None => {
                painter.line_segment([a, b], stroke);
            }
        }
    }
    ui.ctx().request_repaint_after(Duration::from_millis(33));
    response
}

/// Interruptor deslizante (encendido / apagado).
fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = ui.spacing().interact_size.y * egui::vec2(2.0, 1.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *on, tr!("top.advanced")));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let visuals = ui.style().interact_selectable(&response, *on);
        let radius = 0.5 * rect.height();
        let fill = if *on { COLOR_A_B } else { visuals.bg_fill };
        ui.painter().rect(rect, radius, fill, visuals.bg_stroke, egui::StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob = if *on { Color32::BLACK } else { Color32::from_gray(200) };
        ui.painter().circle_filled(egui::pos2(x, rect.center().y), 0.72 * radius, knob);
    }
    response
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).strong().size(15.0));
    ui.separator();
}

fn info_grid(ui: &mut egui::Ui, info: &MediaInfo) {
    egui::Grid::new("info").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
        let mut row = |k: &str, v: String| {
            ui.weak(k);
            ui.label(v);
            ui.end_row();
        };
        row(tr!("info.type"), info.kind.label().to_string());
        if info.kind != MediaKind::Image {
            row(tr!("info.duration"), fmt_time(info.duration));
        }
        if let Some(v) = &info.video {
            row(tr!("info.resolution"), format!("{} × {}", v.width, v.height));
            if info.kind == MediaKind::Video && v.fps > 0.0 {
                row(tr!("info.fps"), format!("{:.2}", v.fps).trim_end_matches('0').trim_end_matches('.').to_string());
            }
            row(tr!("info.codec"), v.codec.to_uppercase());
        }
        row(tr!("info.size"), fmt_bytes(info.size_bytes));
        if let Some(b) = info.bitrate.filter(|_| info.kind != MediaKind::Image) {
            row(tr!("info.bitrate"), format!("{} kb/s", b / 1000));
        }
        row(tr!("info.container"), info.format_name.split(',').next().unwrap_or_default().to_string());
    });
}

impl eframe::App for CatCutApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_drop(&ctx);
        self.handle_keys(&ctx);
        let audio = self.audio_out.as_ref().and_then(|a| a.as_ref());
        if let Some(s) = &mut self.session {
            s.poll(&ctx, audio);
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            if let Some(err) = &self.error {
                ui.label(RichText::new(err).color(Color32::from_rgb(255, 110, 110)));
            }
            ui.add_space(4.0);
        });

        if self.session.is_some() {
            egui::Panel::bottom("export").show(ui, |ui| self.export_bar(ui));
            egui::Panel::right("settings").resizable(true).default_size(330.0).min_size(260.0).show(ui, |ui| self.side_panel(ui));
            if self.session.as_ref().is_some_and(Session::is_timed) {
                egui::Panel::bottom("timeline").show(ui, |ui| self.timeline_panel(ui));
            }
            egui::CentralPanel::no_frame().show(ui, |ui| self.preview_area(ui));
        } else if self.setup.is_some() {
            egui::CentralPanel::default().show(ui, |ui| self.setup_screen(ui));
        } else {
            egui::CentralPanel::default().show(ui, |ui| self.empty_state(ui));
        }

        self.update_dialog(&ctx);

        // Aviso al arrastrar un archivo sobre la ventana
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            painter.rect_filled(screen, 0, Color32::from_black_alpha(180));
            painter.text(screen.center(), egui::Align2::CENTER_CENTER, tr!("drop.release"), egui::FontId::proportional(32.0), Color32::WHITE);
        }
    }
}
