//! Presets: combinaciones de ajustes que se aplican con un clic.
//! Los predefinidos viven en el código; los del usuario se guardan en `catcut_presets.json`
//! junto al ejecutable (o, si ahí no se puede escribir, en la carpeta de datos del usuario).

use serde::{Deserialize, Serialize};

use crate::geometry::{Aspect, Resolution};
use crate::job::builder::{Anim, AnimFormat, AudioBitrate, CutMode, Encoding, ImageFormat, Quality, SizeTarget, Speed, VideoCodec};
use crate::media::probe::MediaKind;

/// Ajustes que guarda un preset. El tramo A–B no se guarda: cambia con cada archivo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresetData {
    pub mode: CutMode,
    pub resolution: Resolution,
    /// Proporción del recorte de encuadre, centrado. `None` = sin recorte.
    pub aspect: Option<Aspect>,
    pub encoding: Encoding,
    pub anim_out: Option<AnimFormat>,
    pub anim: Anim,
    pub merge_tracks: bool,
    pub image_format: ImageFormat,
}

impl Default for PresetData {
    fn default() -> Self {
        Self {
            mode: CutMode::Fast,
            resolution: Resolution::Original,
            aspect: None,
            encoding: Encoding::default(),
            anim_out: None,
            anim: Anim::default(),
            merge_tracks: false,
            image_format: ImageFormat::Png,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    /// Tipo de archivo al que se aplica.
    pub kind: MediaKind,
    #[serde(skip)]
    pub builtin: bool,
    /// Explicación corta (solo los predefinidos).
    #[serde(skip)]
    pub hint: &'static str,
    pub data: PresetData,
}

fn builtin(name: &str, kind: MediaKind, hint: &'static str, data: PresetData) -> Preset {
    Preset { name: name.into(), kind, builtin: true, hint, data }
}

/// Presets que trae la app.
pub fn builtins() -> Vec<Preset> {
    use MediaKind::*;
    let precise = PresetData { mode: CutMode::Precise, ..PresetData::default() };
    let enc = Encoding::default();
    vec![
        builtin(tr!("preset.none"), Video, tr!("preset.none_video_hint"), PresetData::default()),
        builtin(
            tr!("preset.discord"),
            Video,
            tr!("preset.discord_hint"),
            PresetData {
                resolution: Resolution::Short(720),
                encoding: Encoding { target: SizeTarget::Megabytes(20.0), audio: AudioBitrate::Kbps(128), ..enc },
                merge_tracks: true,
                ..precise.clone()
            },
        ),
        builtin(
            tr!("preset.discord_banner"),
            Video,
            tr!("preset.discord_banner_hint"),
            PresetData {
                resolution: Resolution::Custom(680, 240),
                aspect: Some(Aspect::DiscordBanner),
                anim_out: Some(AnimFormat::Gif),
                anim: Anim { fps: 15, colors: 128, ..Anim::default() },
                // Un GIF no admite tamaño objetivo: el límite solo se usa para avisar si la estimación lo pasa.
                encoding: Encoding { target: SizeTarget::Megabytes(10.0), ..enc },
                ..precise.clone()
            },
        ),
        builtin(
            tr!("preset.whatsapp"),
            Video,
            tr!("preset.whatsapp_hint"),
            PresetData {
                resolution: Resolution::Short(720),
                encoding: Encoding { target: SizeTarget::Quality(Quality::Balanced), audio: AudioBitrate::Kbps(128), ..enc },
                merge_tracks: true,
                ..precise.clone()
            },
        ),
        builtin(
            tr!("preset.vertical"),
            Video,
            tr!("preset.vertical_hint"),
            PresetData {
                aspect: Some(Aspect::R9x16),
                encoding: Encoding { target: SizeTarget::Quality(Quality::High), ..enc },
                merge_tracks: true,
                ..precise.clone()
            },
        ),
        builtin(
            tr!("preset.archive"),
            Video,
            tr!("preset.archive_hint"),
            PresetData {
                encoding: Encoding { codec: VideoCodec::H265, target: SizeTarget::Quality(Quality::High), speed: Speed::Slow, audio: AudioBitrate::Keep, ..enc },
                ..precise.clone()
            },
        ),
        builtin(
            tr!("preset.gif_chat"),
            Video,
            tr!("preset.gif_chat_hint"),
            PresetData { resolution: Resolution::Short(480), anim_out: Some(AnimFormat::Gif), ..precise.clone() },
        ),
        builtin(
            tr!("preset.sticker"),
            Video,
            tr!("preset.sticker_hint"),
            PresetData {
                resolution: Resolution::Short(320),
                aspect: Some(Aspect::R1x1),
                anim_out: Some(AnimFormat::Webp),
                encoding: Encoding { image_quality: 75, ..enc },
                ..precise.clone()
            },
        ),
        builtin(tr!("preset.none"), Audio, tr!("preset.none_audio_hint"), PresetData::default()),
        builtin(
            tr!("preset.voice"),
            Audio,
            tr!("preset.voice_hint"),
            PresetData { encoding: Encoding { audio: AudioBitrate::Kbps(64), ..enc }, ..precise.clone() },
        ),
        builtin(
            tr!("preset.music"),
            Audio,
            tr!("preset.music_hint"),
            PresetData { encoding: Encoding { audio: AudioBitrate::Kbps(192), ..enc }, ..precise.clone() },
        ),
        builtin(
            tr!("preset.web"),
            Image,
            tr!("preset.web_hint"),
            PresetData { image_format: ImageFormat::Webp, encoding: Encoding { image_quality: 80, ..enc }, ..PresetData::default() },
        ),
        builtin(
            tr!("preset.jpg_share"),
            Image,
            tr!("preset.jpg_share_hint"),
            PresetData {
                image_format: ImageFormat::Jpg,
                resolution: Resolution::Percent(50),
                encoding: Encoding { image_quality: 85, ..enc },
                ..PresetData::default()
            },
        ),
        builtin(tr!("preset.png"), Image, tr!("preset.png_hint"), PresetData { image_format: ImageFormat::Png, ..PresetData::default() }),
    ]
}

const USER_FILE: &str = "catcut_presets.json";

/// Lee los presets del usuario (junto al ejecutable o en la carpeta de datos del usuario).
/// Si no hay archivo, la lista está vacía.
pub fn load_user() -> Result<Vec<Preset>, String> {
    let Some(path) = crate::config::existing(USER_FILE) else { return Ok(Vec::new()) };
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).map_err(|e| tr!("presets.read_error", path = path.display(), error = e)),
        Err(e) => Err(tr!("presets.read_error", path = path.display(), error = e)),
    }
}

pub fn save_user(presets: &[Preset]) -> Result<(), String> {
    crate::config::write(USER_FILE, &to_json(presets)).map(|_| ()).map_err(|e| tr!("presets.save_error", path = USER_FILE, error = e))
}

fn parse(text: &str) -> Result<Vec<Preset>, serde_json::Error> {
    serde_json::from_str(text)
}

fn to_json(presets: &[Preset]) -> String {
    serde_json::to_string_pretty(presets).unwrap_or_else(|_| "[]".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_presets_round_trip() {
        let mut p = builtins().into_iter().find(|p| p.name == tr!("preset.discord")).unwrap();
        p.builtin = false;
        p.name = "Mi Discord".into();
        p.hint = "";
        let back = parse(&to_json(std::slice::from_ref(&p))).unwrap();
        assert_eq!(back, vec![p]);
    }

    #[test]
    fn builtins_cover_every_kind() {
        let all = builtins();
        for kind in [MediaKind::Video, MediaKind::Audio, MediaKind::Image] {
            assert!(all.iter().filter(|p| p.kind == kind).count() >= 3, "{kind:?}");
        }
        // Los nombres no se repiten dentro de un mismo tipo.
        for p in &all {
            assert_eq!(all.iter().filter(|q| q.kind == p.kind && q.name == p.name).count(), 1, "{}", p.name);
        }
    }
}
