//! Preferencias de la app (idioma, modo avanzado, carpeta de FFmpeg) en `catcut_config.json`.
//!
//! La app es portable: los archivos de preferencias van junto al ejecutable. Si esa carpeta no se
//! puede escribir (Archivos de programa, una app de macOS de solo lectura…), se usan los de la
//! carpeta de datos del usuario, para que lo elegido se recuerde igual.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ffmpeg;

const FILE: &str = "catcut_config.json";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Muestra todas las opciones (si no, modo simple).
    pub advanced: bool,
    /// Carpeta con ffmpeg y ffprobe elegida a mano en la pantalla de bienvenida.
    pub ffmpeg_dir: Option<PathBuf>,
    /// Código del idioma elegido (`en`, `es`…). `None`: inglés.
    pub language: Option<String>,
}

/// Rutas posibles de un archivo de preferencias, en orden: junto al ejecutable y en la carpeta
/// de datos del usuario.
fn candidates(name: &str) -> Vec<PathBuf> {
    [ffmpeg::exe_dir(), ffmpeg::user_data_dir()].into_iter().flatten().map(|d| d.join(name)).collect()
}

/// Archivo de preferencias que existe (el primero de `candidates`), si hay alguno.
pub fn existing(name: &str) -> Option<PathBuf> {
    candidates(name).into_iter().find(|p| p.is_file())
}

/// Guarda un archivo de preferencias donde se pueda: primero junto al ejecutable y, si falla,
/// en la carpeta de datos del usuario. Devuelve dónde quedó.
pub fn write(name: &str, text: &str) -> std::io::Result<PathBuf> {
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "no folder");
    for path in candidates(name) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(&path, text) {
            Ok(()) => {
                // Un archivo viejo en un lugar anterior de la lista taparía al nuevo al leer.
                for older in candidates(name).into_iter().take_while(|p| *p != path) {
                    let _ = std::fs::remove_file(older);
                }
                return Ok(path);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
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
