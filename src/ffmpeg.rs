//! Localiza `ffmpeg` / `ffprobe` y crea comandos listos para usar.
//!
//! Orden de búsqueda:
//! 1. Variable de entorno `CATCUT_FFMPEG_DIR`.
//! 2. La carpeta elegida a mano en la pantalla de bienvenida (guardada en la configuración).
//! 3. `bin/` junto al ejecutable (donde la deja la descarga) o junto al ejecutable mismo.
//! 4. La carpeta de datos del usuario, si la del programa no se podía escribir.
//! 5. El `PATH` del sistema.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::RwLock;

pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// Solo se guarda cuando se encontró: si falta, se vuelve a buscar (por ejemplo tras descargarlo).
static TOOLS: RwLock<Option<&'static Tools>> = RwLock::new(None);
static CUSTOM_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

pub const FFMPEG: &str = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
pub const FFPROBE: &str = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };

pub fn tools() -> Option<&'static Tools> {
    if let Some(t) = *TOOLS.read().unwrap() {
        return Some(t);
    }
    // Se filtra una vez por búsqueda exitosa: son dos rutas, y así los comandos no necesitan candado.
    let found: &'static Tools = Box::leak(Box::new(find_tools()?));
    *TOOLS.write().unwrap() = Some(found);
    Some(found)
}

/// Olvida lo encontrado para que la próxima llamada vuelva a buscar.
pub fn refresh() {
    *TOOLS.write().unwrap() = None;
}

/// Carpeta elegida a mano por el usuario (o ninguna).
pub fn set_custom_dir(dir: Option<PathBuf>) {
    *CUSTOM_DIR.write().unwrap() = dir;
    refresh();
}

/// ¿Esta carpeta tiene ffmpeg y ffprobe?
pub fn has_tools(dir: &Path) -> bool {
    dir.join(FFMPEG).is_file() && dir.join(FFPROBE).is_file()
}

pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Carpeta de datos del usuario, para cuando no se puede escribir junto al programa
/// (por ejemplo una app de macOS que el sistema abre desde una ubicación de solo lectura).
pub fn user_data_dir() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
    Some(if cfg!(windows) {
        var("LOCALAPPDATA")?.join("CatCut")
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support/CatCut")
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))?.join("catcut")
    })
}

fn user_data_bin() -> Option<PathBuf> {
    Some(user_data_dir()?.join("bin"))
}

/// Carpeta donde guardar FFmpeg al descargarlo: `bin/` junto al programa si se puede escribir,
/// si no la carpeta de datos del usuario. La crea si hace falta.
pub fn install_dir() -> Option<PathBuf> {
    let writable = |d: &Path| {
        std::fs::create_dir_all(d).ok()?;
        let probe = d.join(".catcut-prueba");
        std::fs::write(&probe, b"").ok()?;
        let _ = std::fs::remove_file(&probe);
        Some(d.to_path_buf())
    };
    exe_dir().and_then(|d| writable(&d.join("bin"))).or_else(|| user_data_bin().and_then(|d| writable(&d)))
}

fn find_tools() -> Option<Tools> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("CATCUT_FFMPEG_DIR") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(d) = CUSTOM_DIR.read().unwrap().clone() {
        dirs.push(d);
    }
    if let Some(exe_dir) = exe_dir() {
        dirs.push(exe_dir.join("bin"));
        dirs.push(exe_dir);
    }
    dirs.extend(user_data_bin());
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.into_iter()
        .find(|d| has_tools(d))
        .map(|d| Tools { ffmpeg: d.join(FFMPEG), ffprobe: d.join(FFPROBE) })
}

/// Crea un comando sin ventana de consola (en Windows una app gráfica abriría una por cada proceso).
fn hidden(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn missing() -> anyhow::Error {
    anyhow::anyhow!(tr!("setup.not_found"))
}

/// `ffmpeg` con las opciones comunes: sin banner, sin leer stdin y solo errores en el log.
pub fn ffmpeg() -> anyhow::Result<Command> {
    let mut cmd = hidden(&tools().ok_or_else(missing)?.ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
    Ok(cmd)
}

pub fn ffprobe() -> anyhow::Result<Command> {
    let mut cmd = hidden(&tools().ok_or_else(missing)?.ffprobe);
    cmd.args(["-v", "error"]);
    Ok(cmd)
}

/// Formatea segundos como `m:ss.mmm` o `h:mm:ss.mmm`.
pub fn fmt_time(secs: f64) -> String {
    let ms_total = (secs.max(0.0) * 1000.0).round() as u64;
    let ms = ms_total % 1000;
    let s = (ms_total / 1000) % 60;
    let m = (ms_total / 60_000) % 60;
    let h = ms_total / 3_600_000;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{ms:03}")
    } else {
        format!("{m}:{s:02}.{ms:03}")
    }
}

/// Lee `90`, `1:30`, `1:30.5` o `0:01:30.500` (también acepta coma decimal).
pub fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return None;
    }
    let mut total = 0.0;
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    for (i, part) in parts.iter().enumerate() {
        let v: f64 = part.trim().parse().ok()?;
        if v < 0.0 || (i > 0 && v >= 60.0) {
            return None;
        }
        total = total * 60.0 + v;
    }
    Some(total)
}

/// Segundos con 3 decimales, como los espera ffmpeg.
pub fn secs_arg(secs: f64) -> String {
    format!("{:.3}", secs.max(0.0))
}

pub fn fmt_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", b / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_roundtrip() {
        assert_eq!(fmt_time(0.0), "0:00.000");
        assert_eq!(fmt_time(83.5), "1:23.500");
        assert_eq!(fmt_time(3723.004), "1:02:03.004");
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time("1:30,5"), Some(90.5));
        assert_eq!(parse_time("1:02:03.004"), Some(3723.004));
        assert_eq!(parse_time("1:75"), None);
        assert_eq!(parse_time("abc"), None);
    }
}
