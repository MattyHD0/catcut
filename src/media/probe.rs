//! Lectura de metadatos con `ffprobe` (salida JSON).

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::Value;

use crate::ffmpeg;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Video => tr!("kind.video"),
            MediaKind::Audio => tr!("kind.audio"),
            MediaKind::Image => tr!("kind.image"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub codec: String,
    /// Tamaño de visualización (ya con la rotación aplicada).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

#[derive(Clone, Debug)]
pub struct AudioTrack {
    pub codec: String,
    pub channels: u32,
    pub layout: String,
    pub sample_rate: u32,
    pub bitrate: Option<u64>,
    pub title: Option<String>,
    pub language: Option<String>,
}

impl AudioTrack {
    pub fn channels_label(&self) -> String {
        match self.channels {
            1 => tr!("channels.mono").into(),
            2 => tr!("channels.stereo").into(),
            6 => "5.1".into(),
            8 => "7.1".into(),
            n => tr!("channels.count", n = n),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub kind: MediaKind,
    pub format_name: String,
    pub duration: f64,
    pub size_bytes: u64,
    pub bitrate: Option<u64>,
    pub video: Option<VideoInfo>,
    pub audio: Vec<AudioTrack>,
}

impl MediaInfo {
    pub fn file_name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Duración de un fotograma, para avanzar cuadro a cuadro.
    pub fn frame_step(&self) -> f64 {
        match &self.video {
            Some(v) if v.fps > 0.0 => 1.0 / v.fps,
            _ => 0.1,
        }
    }
}

pub fn probe(path: &Path) -> anyhow::Result<MediaInfo> {
    let output = ffmpeg::ffprobe()?
        .args(["-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .context(tr!("probe.run_failed"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("{}\n{}", tr!("probe.unreadable"), err.trim());
    }
    let json: Value = serde_json::from_slice(&output.stdout).context(tr!("probe.bad_output"))?;
    parse(path, &json)
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// ffprobe devuelve muchos números como texto ("12.345").
fn num_of(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

fn parse_rate(text: &str) -> Option<f64> {
    let (n, d) = text.split_once('/')?;
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    (n > 0.0 && d > 0.0).then_some(n / d)
}

fn tag(v: &Value, key: &str) -> Option<String> {
    v.get("tags")?.get(key)?.as_str().map(str::to_string).filter(|s| !s.is_empty())
}

/// Rotación del video (móviles graban en vertical con metadatos de rotación).
fn rotation(stream: &Value) -> i64 {
    let from_side_data = stream
        .get("side_data_list")
        .and_then(Value::as_array)
        .and_then(|list| list.iter().find_map(|sd| num_of(sd, "rotation")));
    let from_tag = tag(stream, "rotate").and_then(|r| r.parse::<f64>().ok());
    from_side_data.or(from_tag).map(|r| r.round() as i64).unwrap_or(0)
}

pub fn parse(path: &Path, json: &Value) -> anyhow::Result<MediaInfo> {
    let format = json.get("format").cloned().unwrap_or(Value::Null);
    let streams = json.get("streams").and_then(Value::as_array).cloned().unwrap_or_default();
    let format_name = str_of(&format, "format_name");

    let video_stream = streams.iter().find(|s| {
        str_of(s, "codec_type") == "video"
            && s.get("disposition").and_then(|d| d.get("attached_pic")).and_then(Value::as_i64) != Some(1)
    });

    let video = video_stream.map(|s| {
        let (mut w, mut h) = (num_of(s, "width").unwrap_or(0.0) as u32, num_of(s, "height").unwrap_or(0.0) as u32);
        if rotation(s).rem_euclid(180) == 90 {
            std::mem::swap(&mut w, &mut h);
        }
        let fps = parse_rate(&str_of(s, "avg_frame_rate"))
            .or_else(|| parse_rate(&str_of(s, "r_frame_rate")))
            .unwrap_or(0.0);
        VideoInfo { codec: str_of(s, "codec_name"), width: w, height: h, fps }
    });

    let audio: Vec<AudioTrack> = streams
        .iter()
        .filter(|s| str_of(s, "codec_type") == "audio")
        .map(|s| AudioTrack {
            codec: str_of(s, "codec_name"),
            channels: num_of(s, "channels").unwrap_or(0.0) as u32,
            layout: str_of(s, "channel_layout"),
            sample_rate: num_of(s, "sample_rate").unwrap_or(0.0) as u32,
            bitrate: num_of(s, "bit_rate").map(|b| b as u64),
            // MKV guarda el nombre en `title`; MP4 en `name` o `handler_name` (salvo los genéricos tipo "SoundHandler").
            title: tag(s, "title")
                .or_else(|| tag(s, "name"))
                .or_else(|| tag(s, "handler_name").filter(|h| !h.contains("Handler"))),
            language: tag(s, "language").filter(|l| l != "und"),
        })
        .collect();

    let is_image_format = format_name.contains("image2") || format_name.ends_with("_pipe");
    let duration = num_of(&format, "duration")
        .or_else(|| video_stream.and_then(|s| num_of(s, "duration")))
        .unwrap_or(0.0);

    let kind = if video.is_some() && (is_image_format || (audio.is_empty() && duration <= 0.0)) {
        MediaKind::Image
    } else if video.is_some() {
        MediaKind::Video
    } else if !audio.is_empty() {
        MediaKind::Audio
    } else {
        bail!(tr!("probe.no_streams"));
    };

    if kind != MediaKind::Image && duration <= 0.0 {
        bail!(tr!("probe.no_duration"));
    }

    let size_bytes = num_of(&format, "size")
        .map(|s| s as u64)
        .or_else(|| std::fs::metadata(path).ok().map(|m| m.len()))
        .unwrap_or(0);

    Ok(MediaInfo {
        path: path.to_path_buf(),
        kind,
        format_name,
        duration: if kind == MediaKind::Image { 0.0 } else { duration },
        size_bytes,
        bitrate: num_of(&format, "bit_rate").map(|b| b as u64),
        video,
        audio,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_video_with_two_audio_tracks_and_rotation() {
        let j = json!({
            "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2", "duration": "12.5", "size": "1000", "bit_rate": "640"},
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080,
                 "avg_frame_rate": "60/1", "side_data_list": [{"rotation": -90}]},
                {"codec_type": "audio", "codec_name": "aac", "channels": 2, "sample_rate": "48000"},
                {"codec_type": "audio", "codec_name": "aac", "channels": 1, "sample_rate": "48000",
                 "tags": {"title": "Mic"}}
            ]
        });
        let info = parse(Path::new("a.mp4"), &j).unwrap();
        assert_eq!(info.kind, MediaKind::Video);
        let v = info.video.unwrap();
        assert_eq!((v.width, v.height), (1080, 1920));
        assert_eq!(v.fps, 60.0);
        assert_eq!(info.audio.len(), 2);
        assert_eq!(info.audio[1].title.as_deref(), Some("Mic"));
    }

    #[test]
    fn detects_image_and_audio() {
        let img = json!({
            "format": {"format_name": "png_pipe"},
            "streams": [{"codec_type": "video", "codec_name": "png", "width": 10, "height": 10}]
        });
        assert_eq!(parse(Path::new("a.png"), &img).unwrap().kind, MediaKind::Image);

        let mp3 = json!({
            "format": {"format_name": "mp3", "duration": "3.0"},
            "streams": [
                {"codec_type": "audio", "codec_name": "mp3", "channels": 2},
                {"codec_type": "video", "codec_name": "mjpeg", "disposition": {"attached_pic": 1}}
            ]
        });
        assert_eq!(parse(Path::new("a.mp3"), &mp3).unwrap().kind, MediaKind::Audio);
    }
}
