//! Mezclador de audio: volumen por pista y por canal, silenciar, quitar pistas y unirlas en una.
//! Genera los filtros de FFmpeg para exportar y para el preview.

use crate::media::probe::AudioTrack;

#[derive(Clone, Debug, PartialEq)]
pub struct TrackMix {
    /// Si la pista se exporta (si no, se elimina del archivo).
    pub include: bool,
    pub muted: bool,
    /// 1.0 = sin cambios.
    pub volume: f32,
    /// Ganancia de cada canal, 1.0 = sin cambios.
    pub channel_gains: Vec<f32>,
    /// Distribución de canales de FFmpeg (`stereo`, `5.1`…), necesaria para `pan`.
    pub layout: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct AudioMix {
    pub tracks: Vec<TrackMix>,
    /// Une todas las pistas incluidas en una sola.
    pub merge: bool,
}

/// Distribución por defecto según el número de canales.
fn default_layout(channels: u32) -> String {
    match channels {
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n}c"),
    }
}

/// Nombres legibles de los canales.
pub fn channel_names(layout: &str, channels: usize) -> Vec<String> {
    let surround = [
        tr!("channel.front_left"),
        tr!("channel.front_right"),
        tr!("channel.center"),
        tr!("channel.lfe"),
        tr!("channel.back_left"),
        tr!("channel.back_right"),
        tr!("channel.side_left"),
        tr!("channel.side_right"),
    ];
    let mono = [tr!("channel.mono")];
    let stereo = [tr!("channel.left"), tr!("channel.right")];
    let names: &[&str] = match layout {
        "mono" => &mono,
        "stereo" => &stereo,
        l if l.starts_with("5.1") => &surround[..6],
        l if l.starts_with("7.1") => &surround,
        _ => &[],
    };
    (0..channels).map(|i| names.get(i).map(|s| s.to_string()).unwrap_or_else(|| tr!("channel.n", n = i + 1))).collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.005
}

impl TrackMix {
    pub fn new(t: &AudioTrack) -> Self {
        let channels = t.channels.max(1);
        let layout = if t.layout.is_empty() { default_layout(channels) } else { t.layout.clone() };
        Self { include: true, muted: false, volume: 1.0, channel_gains: vec![1.0; channels as usize], layout }
    }

    fn effective_volume(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }

    fn channels_touched(&self) -> bool {
        self.channel_gains.iter().any(|g| !near(*g, 1.0))
    }

    /// Cadena de filtros de esta pista, o `None` si no se modifica.
    fn chain(&self) -> Option<String> {
        let mut parts = Vec::new();
        let v = self.effective_volume();
        if !near(v, 1.0) {
            parts.push(format!("volume={v:.3}"));
        }
        if self.channels_touched() {
            let gains: Vec<String> = self.channel_gains.iter().enumerate().map(|(i, g)| format!("c{i}={g:.3}*c{i}")).collect();
            parts.push(format!("pan={}|{}", self.layout, gains.join("|")));
        }
        (!parts.is_empty()).then(|| parts.join(","))
    }
}

/// Cómo quedan las pistas de audio en la salida.
pub struct AudioRouting {
    /// `-filter_complex`, si hace falta.
    pub graph: Option<String>,
    /// Entradas de `-map`, en orden (`0:a:1` o `[a0]`).
    pub maps: Vec<String>,
}

impl AudioMix {
    /// `n` pistas estéreo sin cambios (para pruebas).
    #[cfg(test)]
    pub fn stereo_tracks(n: usize) -> Self {
        let t = TrackMix { include: true, muted: false, volume: 1.0, channel_gains: vec![1.0; 2], layout: "stereo".into() };
        Self { tracks: vec![t; n], merge: false }
    }

    /// Pistas que tendrá el archivo de salida.
    pub fn output_track_count(&self) -> usize {
        let n = self.included_count();
        if self.merge && n > 1 { 1 } else { n }
    }

    pub fn from_tracks(tracks: &[AudioTrack]) -> Self {
        Self { tracks: tracks.iter().map(TrackMix::new).collect(), merge: false }
    }

    /// Sin ningún cambio respecto al original.
    pub fn is_identity(&self) -> bool {
        // Unir una sola pista no cambia nada (pasa con presets que unen pistas en archivos de una pista).
        let merging = self.merge && self.included_count() > 1;
        !merging && self.tracks.iter().all(|t| t.include && t.chain().is_none())
    }

    pub fn included_count(&self) -> usize {
        self.tracks.iter().filter(|t| t.include).count()
    }

    /// Filtros y mapeos para exportar. Las pistas sin cambios se mapean directamente.
    pub fn routing(&self) -> AudioRouting {
        let included: Vec<(usize, &TrackMix)> = self.tracks.iter().enumerate().filter(|(_, t)| t.include).collect();
        let mut chains = Vec::new();
        let mut maps = Vec::new();
        let merging = self.merge && included.len() > 1;
        for (i, t) in &included {
            match (t.chain(), merging) {
                (Some(c), _) => {
                    chains.push(format!("[0:a:{i}]{c}[a{i}]"));
                    maps.push(format!("[a{i}]"));
                }
                // amix necesita etiquetas: la pista sin cambios entra tal cual.
                (None, true) => maps.push(format!("[0:a:{i}]")),
                (None, false) => maps.push(format!("0:a:{i}")),
            }
        }
        if merging {
            let inputs: String = maps.concat();
            chains.push(format!("{inputs}amix=inputs={}:duration=longest:normalize=0[amix]", maps.len()));
            maps = vec!["[amix]".into()];
        }
        AudioRouting { graph: (!chains.is_empty()).then(|| chains.join(";")), maps }
    }

    /// Grafo para el preview: todas las pistas incluidas, con sus ajustes, mezcladas en `[a]`.
    /// `None` si no queda nada que escuchar.
    pub fn preview_graph(&self) -> Option<String> {
        let included: Vec<(usize, &TrackMix)> = self.tracks.iter().enumerate().filter(|(_, t)| t.include).collect();
        if included.is_empty() {
            return None;
        }
        let mut chains = Vec::new();
        let mut labels = String::new();
        for (i, t) in &included {
            let c = t.chain().unwrap_or_else(|| "anull".into());
            chains.push(format!("[0:a:{i}]{c}[p{i}]"));
            labels += &format!("[p{i}]");
        }
        if included.len() > 1 {
            chains.push(format!("{labels}amix=inputs={}:duration=longest:normalize=0[a]", included.len()));
        } else {
            let last = chains.pop().unwrap_or_default();
            chains.push(last.replace(&format!("[p{}]", included[0].0), "[a]"));
        }
        Some(chains.join(";"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_stereo() -> AudioMix {
        let t = |name: &str| AudioTrack {
            codec: "aac".into(),
            channels: 2,
            layout: "stereo".into(),
            sample_rate: 48000,
            bitrate: None,
            title: Some(name.into()),
            language: None,
        };
        AudioMix::from_tracks(&[t("Juego"), t("Mic")])
    }

    #[test]
    fn untouched_maps_directly() {
        let m = two_stereo();
        assert!(m.is_identity());
        let r = m.routing();
        assert!(r.graph.is_none());
        assert_eq!(r.maps, ["0:a:0", "0:a:1"]);
    }

    #[test]
    fn volume_mute_channels_and_exclusion() {
        let mut m = two_stereo();
        m.tracks[0].volume = 0.5;
        m.tracks[0].channel_gains = vec![1.0, 0.2];
        m.tracks[1].muted = true;
        assert!(!m.is_identity());
        let r = m.routing();
        assert_eq!(r.graph.unwrap(), "[0:a:0]volume=0.500,pan=stereo|c0=1.000*c0|c1=0.200*c1[a0];[0:a:1]volume=0.000[a1]");
        assert_eq!(r.maps, ["[a0]", "[a1]"]);

        let mut m = two_stereo();
        m.tracks[0].include = false;
        let r = m.routing();
        assert!(r.graph.is_none());
        assert_eq!(r.maps, ["0:a:1"]);
    }

    #[test]
    fn merge_into_one() {
        let mut m = two_stereo();
        m.merge = true;
        m.tracks[1].volume = 1.5;
        let r = m.routing();
        assert_eq!(r.graph.unwrap(), "[0:a:1]volume=1.500[a1];[0:a:0][a1]amix=inputs=2:duration=longest:normalize=0[amix]");
        assert_eq!(r.maps, ["[amix]"]);
    }

    #[test]
    fn merging_a_single_track_is_no_change() {
        let mut m = AudioMix::stereo_tracks(1);
        m.merge = true;
        assert!(m.is_identity());
        assert_eq!(m.routing().maps, ["0:a:0"]);
        // Con dos pistas pero una quitada, tampoco hay nada que unir.
        let mut m = two_stereo();
        m.merge = true;
        m.tracks[1].include = false;
        assert!(!m.is_identity()); // quitar la pista sí es un cambio
        assert_eq!(m.routing().maps, ["0:a:0"]);
    }

    #[test]
    fn preview_graph() {
        let mut m = two_stereo();
        assert_eq!(
            m.preview_graph().unwrap(),
            "[0:a:0]anull[p0];[0:a:1]anull[p1];[p0][p1]amix=inputs=2:duration=longest:normalize=0[a]"
        );
        m.tracks[0].include = false;
        m.tracks[1].volume = 0.5;
        assert_eq!(m.preview_graph().unwrap(), "[0:a:1]volume=0.500[a]");
        m.tracks[1].include = false;
        assert!(m.preview_graph().is_none());
    }

    #[test]
    fn names() {
        // Las pruebas corren en el idioma de referencia (inglés).
        assert_eq!(channel_names("stereo", 2), ["L", "R"]);
        assert_eq!(channel_names("quad", 4)[3], "Channel 4");
    }
}
