//! Traduce los ajustes de exportación a argumentos de ffmpeg.
//! Es una función pura: se prueba sin ejecutar FFmpeg y la interfaz puede mostrar el comando.

use std::path::{Path, PathBuf};

use crate::ffmpeg::secs_arg;
use crate::geometry::Transform;
use crate::media::probe::MediaKind;
use crate::mix::AudioMix;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CutMode {
    /// Copia los datos sin recodificar: instantáneo, pero corta en fotogramas clave.
    Fast,
    /// Recodifica: corte exacto en el fotograma elegido.
    Precise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ImageFormat {
    Png,
    Jpg,
    Webp,
    Gif,
    Bmp,
}

impl ImageFormat {
    pub const ALL: [ImageFormat; 5] = [Self::Png, Self::Jpg, Self::Webp, Self::Gif, Self::Bmp];

    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => tr!("image_format.png"),
            Self::Jpg => tr!("image_format.jpg"),
            Self::Webp => tr!("image_format.webp"),
            Self::Gif => "GIF",
            Self::Bmp => tr!("image_format.bmp"),
        }
    }

    pub fn from_ext(ext: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.ext() == ext || (ext == "jpeg" && *f == Self::Jpg))
    }
}

/// Códec de video al recodificar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VideoCodec {
    H264,
    H265,
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => tr!("codec.h264"),
            Self::H265 => tr!("codec.h265"),
        }
    }
    fn encoder(self) -> &'static str {
        match self {
            Self::H264 => "libx264",
            Self::H265 => "libx265",
        }
    }
}

/// Niveles de calidad comprensibles; por dentro son valores CRF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    Max,
    High,
    Balanced,
    Small,
    Tiny,
}

impl Quality {
    pub const ALL: [Quality; 5] = [Self::Max, Self::High, Self::Balanced, Self::Small, Self::Tiny];

    pub fn label(self) -> &'static str {
        match self {
            Self::Max => tr!("quality.max"),
            Self::High => tr!("quality.high"),
            Self::Balanced => tr!("quality.balanced"),
            Self::Small => tr!("quality.small"),
            Self::Tiny => tr!("quality.tiny"),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Max => tr!("quality.max_hint"),
            Self::High => tr!("quality.high_hint"),
            Self::Balanced => tr!("quality.balanced_hint"),
            Self::Small => tr!("quality.small_hint"),
            Self::Tiny => tr!("quality.tiny_hint"),
        }
    }

    pub fn crf(self, codec: VideoCodec) -> u32 {
        let base = match self {
            Self::Max => 17,
            Self::High => 20,
            Self::Balanced => 23,
            Self::Small => 27,
            Self::Tiny => 31,
        };
        // x265 da la misma calidad visual con un CRF algo mayor.
        if codec == VideoCodec::H265 { base + 3 } else { base }
    }
}

/// Velocidad del codificador: más lento comprime mejor con la misma calidad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Speed {
    Fast,
    Normal,
    Slow,
}

impl Speed {
    pub const ALL: [Speed; 3] = [Self::Fast, Self::Normal, Self::Slow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => tr!("speed.fast"),
            Self::Normal => tr!("speed.normal"),
            Self::Slow => tr!("speed.slow"),
        }
    }
    fn preset(self) -> &'static str {
        match self {
            Self::Fast => "veryfast",
            Self::Normal => "medium",
            Self::Slow => "slow",
        }
    }
}

/// Qué controla el tamaño del video.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SizeTarget {
    /// Calidad constante: el tamaño depende del contenido.
    Quality(Quality),
    /// Tamaño final aproximado en MB (codificación en dos pasadas).
    Megabytes(f64),
}

/// Audio al recodificar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioBitrate {
    /// En video: copiar el audio sin tocarlo. En archivos de audio: calidad alta automática.
    Keep,
    Kbps(u32),
}

pub const AUDIO_KBPS: [u32; 5] = [320, 192, 128, 96, 64];

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Encoding {
    pub codec: VideoCodec,
    pub target: SizeTarget,
    pub speed: Speed,
    pub audio: AudioBitrate,
    /// Calidad de JPG / WebP, de 1 a 100.
    pub image_quality: u32,
}

impl Default for Encoding {
    fn default() -> Self {
        Self {
            codec: VideoCodec::H264,
            target: SizeTarget::Quality(Quality::High),
            speed: Speed::Normal,
            audio: AudioBitrate::Kbps(192),
            image_quality: 90,
        }
    }
}

/// Formato animado al exportar un tramo de video como imagen en movimiento.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnimFormat {
    Gif,
    Webp,
}

impl AnimFormat {
    pub fn ext(self) -> &'static str {
        match self {
            AnimFormat::Gif => "gif",
            AnimFormat::Webp => "webp",
        }
    }
}

/// Opciones del GIF / WebP animado.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Anim {
    pub format: AnimFormat,
    pub fps: u32,
    /// Repetir sin fin (si no, se reproduce una vez).
    pub loop_forever: bool,
    /// Colores de la paleta del GIF (2–256).
    pub colors: u32,
    /// Tramado: degradados más suaves a cambio de algo más de peso.
    pub dither: bool,
}

impl Default for Anim {
    fn default() -> Self {
        Self { format: AnimFormat::Gif, fps: 15, loop_forever: true, colors: 256, dither: true }
    }
}

pub const ANIM_FPS: [u32; 4] = [10, 15, 20, 25];
pub const GIF_COLORS: [u32; 3] = [256, 128, 64];

#[derive(Clone, Debug)]
pub struct ExportSettings {
    pub input: PathBuf,
    pub output: PathBuf,
    pub kind: MediaKind,
    pub start: f64,
    pub end: f64,
    pub duration_total: f64,
    pub mode: CutMode,
    pub image_format: ImageFormat,
    pub transform: Transform,
    pub encoding: Encoding,
    /// Si es un video exportado como GIF o WebP animado.
    pub anim: Option<Anim>,
    /// Fotogramas por segundo del original (para no subir los del GIF por encima).
    pub source_fps: f64,
    /// Volumen por pista y canal, pistas quitadas o unidas.
    pub mix: AudioMix,
    /// Bitrate total original del audio (kb/s), para el cálculo de tamaño objetivo.
    pub source_audio_kbps: u32,
    /// Prefijo de los archivos temporales de la codificación en dos pasadas.
    pub pass_log: PathBuf,
}

impl ExportSettings {
    /// Duración que tendrá el archivo exportado (para la barra de progreso).
    pub fn output_duration(&self) -> f64 {
        match self.kind {
            MediaKind::Image => 0.0,
            _ => (self.end - self.start).max(0.0),
        }
    }

    /// Bitrate total del audio de salida en kb/s.
    pub fn audio_kbps(&self) -> u32 {
        if self.is_anim() {
            return 0;
        }
        let tracks = self.mix.output_track_count() as u32;
        match self.encoding.audio {
            AudioBitrate::Keep if self.mix.is_identity() => self.source_audio_kbps,
            // Con cambios de audio "copiar" no es posible: se usa AAC a 192 kb/s.
            AudioBitrate::Keep => 192 * tracks,
            AudioBitrate::Kbps(k) => k * tracks,
        }
    }

    /// Bitrate de video para alcanzar el tamaño objetivo, o `None` en modo calidad.
    pub fn target_video_kbps(&self) -> Option<u32> {
        let SizeTarget::Megabytes(mb) = self.encoding.target else { return None };
        let secs = self.output_duration().max(0.1);
        // MB decimales (1.000.000 bytes): así el archivo cabe tanto si el límite se mide en MB como en MiB.
        // Un 3 % de margen cubre el contenedor y la imprecisión del codificador.
        let total_kbps = mb * 1_000_000.0 * 8.0 / 1000.0 / secs * 0.97;
        Some(((total_kbps - self.audio_kbps() as f64).max(50.0)) as u32)
    }

    /// Video exportado como GIF o WebP animado.
    pub fn is_anim(&self) -> bool {
        self.kind == MediaKind::Video && self.anim.is_some()
    }

    fn reencodes(&self) -> bool {
        self.is_anim() || effective_mode(self.kind, self.mode, &self.transform, &self.mix) == CutMode::Precise
    }

    fn two_pass(&self) -> bool {
        self.kind == MediaKind::Video && !self.is_anim() && self.reencodes() && self.target_video_kbps().is_some()
    }
}

/// Modo real de exportación: recortar el encuadre o cambiar el tamaño obliga a recodificar el video,
/// y en un archivo de audio cualquier cambio de volumen o pistas obliga a recodificar el audio.
/// (En un video, cambiar solo el audio no obliga a recodificar la imagen.)
pub fn effective_mode(kind: MediaKind, mode: CutMode, transform: &Transform, mix: &AudioMix) -> CutMode {
    match kind {
        MediaKind::Video if !transform.is_identity() => CutMode::Precise,
        MediaKind::Audio if !mix.is_identity() => CutMode::Precise,
        _ => mode,
    }
}

fn lower_ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Extensión de salida según el tipo de archivo, el modo y la extensión de entrada.
pub fn output_ext(input: &Path, kind: MediaKind, mode: CutMode, image_format: ImageFormat, anim: Option<AnimFormat>) -> String {
    let ext = lower_ext(input);
    match kind {
        MediaKind::Image => image_format.ext().to_string(),
        MediaKind::Video if anim.is_some() => anim.map(AnimFormat::ext).unwrap_or("gif").to_string(),
        MediaKind::Video => match mode {
            CutMode::Fast if !ext.is_empty() => ext,
            CutMode::Fast => "mkv".into(),
            // Al recodificar se usa H.264/H.265 + AAC, que solo caben en estos contenedores.
            CutMode::Precise if matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "mkv") => ext,
            CutMode::Precise => "mp4".into(),
        },
        MediaKind::Audio => match mode {
            CutMode::Fast if !ext.is_empty() => ext,
            CutMode::Fast => "mka".into(),
            CutMode::Precise if audio_codec_for(&ext, AudioBitrate::Keep).is_some() => ext,
            CutMode::Precise => "m4a".into(),
        },
    }
}

/// Códec de audio según la extensión de salida, con el bitrate elegido si el formato lo admite.
fn audio_codec_for(ext: &str, bitrate: AudioBitrate) -> Option<Vec<String>> {
    let v = |items: &[&str]| items.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let kbps = match bitrate {
        AudioBitrate::Kbps(k) => Some(format!("{k}k")),
        AudioBitrate::Keep => None,
    };
    Some(match (ext, kbps) {
        ("mp3", None) => v(&["-c:a", "libmp3lame", "-q:a", "2"]),
        ("mp3", Some(k)) => v(&["-c:a", "libmp3lame", "-b:a", &k]),
        ("m4a" | "aac" | "mp4", k) => v(&["-c:a", "aac", "-b:a", k.as_deref().unwrap_or("192k")]),
        ("ogg", None) => v(&["-c:a", "libvorbis", "-q:a", "6"]),
        ("ogg", Some(k)) => v(&["-c:a", "libvorbis", "-b:a", &k]),
        ("opus", k) => v(&["-c:a", "libopus", "-b:a", k.as_deref().unwrap_or("160k")]),
        // Formatos sin pérdida: el bitrate no aplica.
        ("flac", _) => v(&["-c:a", "flac"]),
        ("wav", _) => v(&["-c:a", "pcm_s16le"]),
        _ => return None,
    })
}

/// Si el formato de audio de salida no tiene compresión ajustable.
pub fn audio_is_lossless(ext: &str) -> bool {
    matches!(ext, "flac" | "wav")
}

fn is_mp4_family(ext: &str) -> bool {
    matches!(ext, "mp4" | "mov" | "m4v" | "m4a")
}

const NULL_OUTPUT: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

fn add(a: &mut Vec<String>, items: &[&str]) {
    a.extend(items.iter().map(|x| x.to_string()));
}

/// Búsqueda, entrada y duración del tramo.
fn input_args(s: &ExportSettings, a: &mut Vec<String>) {
    // -ss antes de -i: búsqueda rápida; al recodificar, FFmpeg igualmente corta exacto.
    if s.start > 0.0 {
        add(a, &["-ss", &secs_arg(s.start)]);
    }
    let full_length = s.start <= 0.0 && s.end >= s.duration_total;
    let duration = (!full_length).then(|| secs_arg(s.end - s.start));
    // En GIF/WebP animado la duración limita la entrada: palettegen solo entrega la paleta cuando
    // su entrada termina, y con -t de salida FFmpeg seguiría decodificando hasta el final del
    // archivo guardando cada fotograma en memoria (gigas de RAM en videos largos).
    let limit_input = s.is_anim();
    if let (true, Some(d)) = (limit_input, &duration) {
        add(a, &["-t", d]);
    }
    add(a, &["-i"]);
    a.push(s.input.to_string_lossy().into_owned());
    if let (false, Some(d)) = (limit_input, &duration) {
        add(a, &["-t", d]);
    }
}

/// Filtros y codificador de video. `pass` es 1 o 2 en la codificación en dos pasadas.
fn video_encoder_args(s: &ExportSettings, pass: Option<u8>, out_ext: &str, a: &mut Vec<String>) {
    let enc = &s.encoding;
    if let Some(filter) = s.transform.filter() {
        add(a, &["-vf", &filter]);
    }
    add(a, &["-c:v", enc.codec.encoder(), "-preset", enc.speed.preset()]);
    match (s.target_video_kbps(), enc.target) {
        (Some(kbps), _) => add(a, &["-b:v", &format!("{kbps}k")]),
        (None, SizeTarget::Quality(q)) => add(a, &["-crf", &q.crf(enc.codec).to_string()]),
        (None, SizeTarget::Megabytes(_)) => unreachable!(),
    }
    if let Some(n) = pass {
        let log = s.pass_log.to_string_lossy().into_owned();
        add(a, &["-pass", &n.to_string()]);
        match enc.codec {
            VideoCodec::H264 => add(a, &["-passlogfile", &log]),
            VideoCodec::H265 => add(a, &["-x265-stats", &format!("{log}.x265")]),
        }
    }
    add(a, &["-pix_fmt", "yuv420p"]);
    if enc.codec == VideoCodec::H265 && is_mp4_family(out_ext) {
        add(a, &["-tag:v", "hvc1"]); // para que se reproduzca en dispositivos Apple
    }
}

/// Filtros y codificador del GIF / WebP animado (sin entrada ni salida).
fn anim_args(s: &ExportSettings, anim: Anim, a: &mut Vec<String>) {
    // Nunca más fotogramas por segundo que el original.
    let fps = if s.source_fps > 0.0 { (anim.fps as f64).min(s.source_fps) } else { anim.fps as f64 };
    let mut chain = vec![format!("fps={}", fmt_fps(fps))];
    chain.extend(s.transform.filter());
    if anim.format == AnimFormat::Gif {
        // Paleta propia del tramo: mucha mejor calidad que la paleta genérica de 256 colores.
        let dither = if anim.dither { "dither=bayer:bayer_scale=5" } else { "dither=none" };
        chain.push(format!(
            "split[s0][s1];[s0]palettegen=max_colors={}:stats_mode=diff[p];[s1][p]paletteuse={dither}:diff_mode=rectangle",
            anim.colors.clamp(2, 256)
        ));
    }
    add(a, &["-map", "0:v:0", "-vf", &chain.join(","), "-an"]);
    match anim.format {
        // GIF: 0 = repetir siempre, -1 = una vez.
        AnimFormat::Gif => add(a, &["-loop", if anim.loop_forever { "0" } else { "-1" }]),
        // WebP: 0 = repetir siempre, 1 = una vez.
        AnimFormat::Webp => add(a, &[
            "-c:v", "libwebp_anim",
            "-quality", &s.encoding.image_quality.clamp(1, 100).to_string(),
            "-loop", if anim.loop_forever { "0" } else { "1" },
        ]),
    }
}

fn fmt_fps(fps: f64) -> String {
    if fps.fract().abs() < 1e-6 { format!("{}", fps as u32) } else { format!("{fps:.3}") }
}

/// Comandos de ffmpeg a ejecutar en orden (dos si hay tamaño objetivo), sin el programa ni las
/// opciones globales de progreso.
pub fn build_commands(s: &ExportSettings) -> Vec<Vec<String>> {
    let mut a: Vec<String> = Vec::new();
    let out_ext = lower_ext(&s.output);

    if s.kind == MediaKind::Image {
        add(&mut a, &["-i"]);
        a.push(s.input.to_string_lossy().into_owned());
        add(&mut a, &["-map", "0:v:0", "-frames:v", "1", "-update", "1"]);
        let mut filters: Vec<String> = s.transform.filter().into_iter().collect();
        if s.image_format == ImageFormat::Gif {
            filters.push("split[a][b];[a]palettegen[p];[b][p]paletteuse".into());
        }
        if !filters.is_empty() {
            add(&mut a, &["-vf", &filters.join(",")]);
        }
        let q = s.encoding.image_quality.clamp(1, 100);
        match s.image_format {
            // JPG: -q:v va de 2 (mejor) a 31 (peor).
            ImageFormat::Jpg => add(&mut a, &["-q:v", &(2 + (100 - q) * 29 / 99).to_string()]),
            ImageFormat::Webp => add(&mut a, &["-quality", &q.to_string()]),
            ImageFormat::Gif | ImageFormat::Png | ImageFormat::Bmp => {}
        }
        a.push(s.output.to_string_lossy().into_owned());
        return vec![a];
    }

    if let (true, Some(anim)) = (s.is_anim(), s.anim) {
        input_args(s, &mut a);
        anim_args(s, anim, &mut a);
        a.push(s.output.to_string_lossy().into_owned());
        return vec![a];
    }

    let mut commands = Vec::new();
    if s.two_pass() {
        // Primera pasada: solo analiza el video, sin audio ni archivo de salida.
        let mut p1 = Vec::new();
        input_args(s, &mut p1);
        add(&mut p1, &["-map", "0:v:0"]);
        video_encoder_args(s, Some(1), &out_ext, &mut p1);
        add(&mut p1, &["-an", "-f", "null", NULL_OUTPUT]);
        commands.push(p1);
    }

    input_args(s, &mut a);
    let audio_touched = !s.mix.is_identity();
    let routing = s.mix.routing();
    if audio_touched {
        if let Some(graph) = &routing.graph {
            add(&mut a, &["-filter_complex", graph]);
        }
    }
    // Pistas de audio a incluir: todas las del original, o las que deja el mezclador.
    let map_audio = |a: &mut Vec<String>, optional: bool| {
        if !audio_touched {
            add(a, &["-map", if optional { "0:a?" } else { "0:a" }]);
        } else if routing.maps.is_empty() {
            add(a, &["-an"]);
        } else {
            for m in &routing.maps {
                add(a, &["-map", m]);
            }
        }
    };
    match (s.kind, s.reencodes()) {
        (MediaKind::Video, false) if !audio_touched => {
            add(&mut a, &["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-avoid_negative_ts", "make_zero"]);
        }
        (MediaKind::Video, reencode) => {
            add(&mut a, &["-map", "0:v:0"]);
            map_audio(&mut a, true);
            if reencode {
                video_encoder_args(s, s.two_pass().then_some(2), &out_ext, &mut a);
            } else {
                // Solo cambió el audio: la imagen se sigue copiando tal cual.
                add(&mut a, &["-c:v", "copy", "-avoid_negative_ts", "make_zero"]);
            }
            if !routing.maps.is_empty() || !audio_touched {
                match (s.encoding.audio, audio_touched) {
                    (AudioBitrate::Keep, false) => add(&mut a, &["-c:a", "copy"]),
                    (AudioBitrate::Keep, true) => add(&mut a, &["-c:a", "aac", "-b:a", "192k"]),
                    (AudioBitrate::Kbps(k), _) => add(&mut a, &["-c:a", "aac", "-b:a", &format!("{k}k")]),
                }
            }
        }
        (MediaKind::Audio, false) => {
            add(&mut a, &["-map", "0:a", "-c", "copy", "-avoid_negative_ts", "make_zero"]);
        }
        (MediaKind::Audio, true) => {
            map_audio(&mut a, false);
            let codec = audio_codec_for(&out_ext, s.encoding.audio)
                .unwrap_or_else(|| vec!["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
            a.extend(codec);
        }
        (MediaKind::Image, _) => unreachable!(),
    }

    if is_mp4_family(&out_ext) {
        add(&mut a, &["-movflags", "+faststart"]);
    }
    a.push(s.output.to_string_lossy().into_owned());
    commands.push(a);
    commands
}

/// Codifica solo el video de un fragmento y lo escribe por stdout, para estimar el tamaño final.
pub fn sample_args(s: &ExportSettings, from: f64, len: f64) -> Vec<String> {
    let mut t = s.clone();
    t.start = from;
    t.end = from + len;
    t.duration_total = f64::MAX; // fuerza -t
    let mut a = Vec::new();
    input_args(&t, &mut a);
    if let (true, Some(anim)) = (t.is_anim(), t.anim) {
        anim_args(&t, anim, &mut a);
        add(&mut a, &["-f", anim.format.ext(), "-"]);
        return a;
    }
    add(&mut a, &["-map", "0:v:0"]);
    video_encoder_args(&t, None, "mkv", &mut a);
    add(&mut a, &["-an", "-f", "matroska", "-"]);
    a
}

/// El comando final (el único, salvo en dos pasadas).
#[cfg(test)]
pub fn build_args(s: &ExportSettings) -> Vec<String> {
    build_commands(s).pop().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(kind: MediaKind, input: &str, output: &str, mode: CutMode) -> ExportSettings {
        ExportSettings {
            input: input.into(),
            output: output.into(),
            kind,
            start: 5.0,
            end: 12.5,
            duration_total: 60.0,
            mode,
            image_format: ImageFormat::Png,
            anim: None,
            source_fps: 60.0,
            transform: Transform::default(),
            encoding: Encoding::default(),
            mix: AudioMix::stereo_tracks(2),
            source_audio_kbps: 256,
            pass_log: "pass".into(),
        }
    }

    #[test]
    fn fast_video_cut_copies_streams() {
        let a = build_args(&settings(MediaKind::Video, "in.mp4", "out.mp4", CutMode::Fast)).join(" ");
        assert_eq!(
            a,
            "-ss 5.000 -i in.mp4 -t 7.500 -map 0:v:0 -map 0:a? -c copy -avoid_negative_ts make_zero -movflags +faststart out.mp4"
        );
    }

    #[test]
    fn precise_video_reencodes_all_audio_tracks() {
        let a = build_args(&settings(MediaKind::Video, "in.mkv", "out.mkv", CutMode::Precise)).join(" ");
        assert!(a.contains("-c:v libx264"));
        assert!(a.contains("-map 0:a?"));
        assert!(!a.contains("movflags"), "mkv no admite movflags");
    }

    #[test]
    fn full_length_has_no_seek() {
        let mut s = settings(MediaKind::Audio, "in.mp3", "out.mp3", CutMode::Precise);
        s.start = 0.0;
        s.end = 60.0;
        let a = build_args(&s).join(" ");
        assert_eq!(a, "-i in.mp3 -map 0:a -c:a libmp3lame -b:a 192k out.mp3");
        s.encoding.audio = AudioBitrate::Keep;
        assert_eq!(build_args(&s).join(" "), "-i in.mp3 -map 0:a -c:a libmp3lame -q:a 2 out.mp3");
    }

    #[test]
    fn output_extensions() {
        let p = Path::new("clip.webm");
        assert_eq!(output_ext(p, MediaKind::Video, CutMode::Fast, ImageFormat::Png, None), "webm");
        assert_eq!(output_ext(p, MediaKind::Video, CutMode::Precise, ImageFormat::Png, None), "mp4");
        assert_eq!(output_ext(Path::new("a.wma"), MediaKind::Audio, CutMode::Precise, ImageFormat::Png, None), "m4a");
        assert_eq!(output_ext(Path::new("a.png"), MediaKind::Image, CutMode::Fast, ImageFormat::Webp, None), "webp");
    }

    #[test]
    fn crop_forces_reencode_even_in_fast_mode() {
        let mut s = settings(MediaKind::Video, "in.mp4", "out.mp4", CutMode::Fast);
        s.transform = Transform { crop: Some((420, 0, 1080, 1080)), scale: Some((720, 720)) };
        let a = build_args(&s).join(" ");
        assert!(a.contains("-vf crop=1080:1080:420:0,scale=720:720:flags=lanczos -c:v libx264"), "{a}");
        assert!(!a.contains("-c copy"));
    }

    #[test]
    fn image_gif_with_scale() {
        let mut s = settings(MediaKind::Image, "a.png", "a.gif", CutMode::Fast);
        s.image_format = ImageFormat::Gif;
        s.transform = Transform { crop: None, scale: Some((400, 300)) };
        assert_eq!(
            build_args(&s).join(" "),
            "-i a.png -map 0:v:0 -frames:v 1 -update 1 -vf scale=400:300:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse a.gif"
        );
    }

    #[test]
    fn image_to_jpg() {
        let mut s = settings(MediaKind::Image, "a.png", "a.jpg", CutMode::Fast);
        s.image_format = ImageFormat::Jpg;
        s.encoding.image_quality = 100;
        assert_eq!(build_args(&s).join(" "), "-i a.png -map 0:v:0 -frames:v 1 -update 1 -q:v 2 a.jpg");
        s.encoding.image_quality = 1;
        assert!(build_args(&s).join(" ").contains("-q:v 31"));
    }

    #[test]
    fn quality_mode_uses_crf_per_codec() {
        let mut s = settings(MediaKind::Video, "in.mp4", "out.mp4", CutMode::Precise);
        s.encoding.target = SizeTarget::Quality(Quality::Small);
        s.encoding.codec = VideoCodec::H265;
        s.encoding.speed = Speed::Slow;
        s.encoding.audio = AudioBitrate::Keep;
        let a = build_args(&s).join(" ");
        assert!(a.contains("-c:v libx265 -preset slow -crf 30 -pix_fmt yuv420p -tag:v hvc1 -c:a copy"), "{a}");
    }

    #[test]
    fn audio_only_change_keeps_video_copy() {
        let mut s = settings(MediaKind::Video, "in.mp4", "out.mp4", CutMode::Fast);
        s.mix.tracks[1].muted = true;
        s.encoding.audio = AudioBitrate::Keep;
        let a = build_args(&s).join(" ");
        assert_eq!(
            a,
            "-ss 5.000 -i in.mp4 -t 7.500 -filter_complex [0:a:1]volume=0.000[a1] -map 0:v:0 -map 0:a:0 -map [a1] \
             -c:v copy -avoid_negative_ts make_zero -c:a aac -b:a 192k -movflags +faststart out.mp4"
        );
    }

    #[test]
    fn all_tracks_removed_means_no_audio() {
        let mut s = settings(MediaKind::Video, "in.mp4", "out.mp4", CutMode::Precise);
        for t in &mut s.mix.tracks {
            t.include = false;
        }
        let a = build_args(&s).join(" ");
        assert!(a.contains("-map 0:v:0 -an -c:v libx264"), "{a}");
        assert!(!a.contains("-c:a"));
    }

    #[test]
    fn audio_file_change_forces_reencode() {
        let mut s = settings(MediaKind::Audio, "in.mp3", "out.mp3", CutMode::Fast);
        s.mix = AudioMix::stereo_tracks(1);
        s.mix.tracks[0].volume = 0.5;
        assert_eq!(effective_mode(s.kind, s.mode, &s.transform, &s.mix), CutMode::Precise);
        let a = build_args(&s).join(" ");
        assert!(a.contains("-filter_complex [0:a:0]volume=0.500[a0] -map [a0] -c:a libmp3lame"), "{a}");
    }

    #[test]
    fn video_to_gif_and_webp() {
        let mut s = settings(MediaKind::Video, "in.mp4", "out.gif", CutMode::Fast);
        s.anim = Some(Anim { colors: 128, ..Anim::default() });
        s.transform = Transform { crop: None, scale: Some((480, 270)) };
        s.mix.tracks[0].muted = true; // el audio no importa en un GIF
        assert_eq!(s.audio_kbps(), 0);
        let cmds = build_commands(&s);
        assert_eq!(cmds.len(), 1);
        assert_eq!(
            cmds[0].join(" "),
            "-ss 5.000 -t 7.500 -i in.mp4 -map 0:v:0 -vf fps=15,scale=480:270:flags=lanczos,split[s0][s1];\
             [s0]palettegen=max_colors=128:stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle \
             -an -loop 0 out.gif"
        );
        assert_eq!(output_ext(Path::new("in.mp4"), MediaKind::Video, CutMode::Fast, ImageFormat::Png, Some(AnimFormat::Gif)), "gif");

        // Origen a 12 fps: el GIF no sube a 15. WebP sin repetición.
        s.source_fps = 12.0;
        s.anim = Some(Anim { format: AnimFormat::Webp, loop_forever: false, ..Anim::default() });
        s.output = "out.webp".into();
        let a = build_args(&s).join(" ");
        assert!(a.contains("-vf fps=12,scale=480:270:flags=lanczos -an -c:v libwebp_anim -quality 90 -loop 1 out.webp"), "{a}");

        let sample = sample_args(&s, 6.0, 3.0).join(" ");
        assert!(sample.ends_with("-loop 1 -f webp -"), "{sample}");
    }

    #[test]
    fn target_size_runs_two_passes() {
        let mut s = settings(MediaKind::Video, "in.mp4", "out.mp4", CutMode::Precise);
        s.encoding.target = SizeTarget::Megabytes(10.0);
        s.encoding.audio = AudioBitrate::Kbps(128);
        let cmds = build_commands(&s);
        assert_eq!(cmds.len(), 2);
        // 10 MB en 7,5 s: 10·8000/7,5·0,97 ≈ 10347 kb/s, menos 2×128 de audio
        assert_eq!(s.target_video_kbps(), Some(10090));
        let p1 = cmds[0].join(" ");
        assert!(p1.contains("-b:v 10090k -pass 1 -passlogfile pass"), "{p1}");
        assert!(p1.ends_with(&format!("-an -f null {NULL_OUTPUT}")));
        let p2 = cmds[1].join(" ");
        assert!(p2.contains("-pass 2") && p2.contains("-c:a aac -b:a 128k") && p2.ends_with("out.mp4"), "{p2}");
    }
}
