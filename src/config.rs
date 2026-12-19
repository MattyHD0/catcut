//! Preferencias de la app (idioma, modo avanzado, carpeta de FFmpeg) en `catcut_config.json`.
//!
//! Los archivos de preferencias van en la carpeta de configuración del usuario: `%APPDATA%\CatCut`
//! en Windows, `~/.config/catcut` (o `$XDG_CONFIG_HOME/catcut`) en Linux y
//! `~/Library/Application Support/CatCut` en macOS. Los que versiones anteriores dejaron junto al
//! ejecutable o en la carpeta de datos se mueven ahí la primera vez que se leen.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ffmpeg;

const FILE: &str = "catcut_config.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Muestra todas las opciones (si no, modo simple).
    pub advanced: bool,
    /// Carpeta con ffmpeg y ffprobe elegida a mano en la pantalla de bienvenida.
    pub ffmpeg_dir: Option<PathBuf>,
    /// Código del idioma elegido (`en`, `es`…). `None`: inglés.
    pub language: Option<String>,
    /// Buscar una versión nueva en GitHub al arrancar.
    pub check_updates: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { advanced: false, ffmpeg_dir: None, language: None, check_updates: true }
    }
}

/// Carpeta de configuración del usuario para CatCut.
pub fn user_config_dir() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    Some(if cfg!(windows) {
        var("APPDATA")?.join("CatCut")
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support/CatCut")
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))?.join("catcut")
    })
}

/// Dónde guardaban este archivo las versiones anteriores: junto al ejecutable y en la carpeta de datos.
fn legacy_paths(name: &str) -> Vec<PathBuf> {
    [ffmpeg::exe_dir(), ffmpeg::user_data_dir()].into_iter().flatten().map(|d| d.join(name)).collect()
}

/// Archivo de preferencias, si existe. Si solo está en un lugar antiguo, lo mueve a la carpeta de
/// configuración (si no se puede, lo lee desde donde está).
pub fn existing(name: &str) -> Option<PathBuf> {
    let path = user_config_dir()?.join(name);
    if path.is_file() {
        return Some(path);
    }
    let old = legacy_paths(name).into_iter().find(|p| p.is_file())?;
    let moved = path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::copy(&old, &path).is_ok();
    if moved {
        let _ = std::fs::remove_file(&old);
        Some(path)
    } else {
        Some(old)
    }
}

/// Guarda un archivo de preferencias en la carpeta de configuración. Devuelve dónde quedó.
pub fn write(name: &str, text: &str) -> std::io::Result<PathBuf> {
    let dir = user_config_dir().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no config folder"))?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    std::fs::write(&path, text)?;
    // Una copia vieja en un lugar antiguo ya no hace falta.
    for old in legacy_paths(name) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

/// Lee las preferencias. Si no hay archivo o no se entiende, se usan las de fábrica.
pub fn load() -> Config {
    existing(FILE)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Guarda las preferencias. Si no se puede escribir en ningún sitio, solo no se recuerdan.
pub fn save(c: &Config) {
    if let Ok(text) = serde_json::to_string_pretty(c) {
        let _ = write(FILE, &text);
    }
}
