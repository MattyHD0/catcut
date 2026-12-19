//! Actualizaciones: al arrancar se mira la última release de GitHub y, si es más nueva, la interfaz
//! ofrece descargarla. La descarga reemplaza el ejecutable y abre la versión nueva.
//!
//! - La release se lee de la API de GitHub (`releases/latest`: sin borradores ni pre-releases).
//! - El ejecutable de cada plataforma es `catcut-v<versión>-<plataforma>(.exe)`, como lo sube
//!   `.github/workflows/release.yml`. Mientras no esté subido no se ofrece la actualización.
//! - Se comprueba el tamaño y, si GitHub lo da, el SHA-256 de la descarga.
//! - Un ejecutable en uso no se puede sobrescribir en Windows, pero sí renombrar: el actual pasa a
//!   `<nombre>.old` y el nuevo ocupa su lugar. El `.old` se borra en el siguiente arranque.
//! - `CATCUT_PRETEND_VERSION=1.0.0` hace creer a la app que es esa versión (para probar).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;

use crate::setup;

const LATEST_URL: &str = "https://api.github.com/repos/MattyHD0/catcut/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/MattyHD0/catcut/releases";

/// Ejecutable de una release para esta plataforma.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// SHA-256 en hexadecimal, si GitHub lo publica.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Versión sin la "v" (1.2.3).
    pub version: String,
    pub notes: String,
    /// Página de la release en GitHub.
    pub page: String,
    pub asset: Asset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Comprobando, sin comprobar o sin novedades: no se muestra nada.
    Idle,
    Available(Release),
    Downloading { release: Release, done: u64, total: u64 },
    Failed { release: Release, error: String },
    /// La versión nueva ya se abrió: la app tiene que cerrarse.
    Restart,
}

pub struct Updater {
    state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
    /// "Más tarde": no se vuelve a mostrar hasta el próximo arranque.
    pub dismissed: bool,
    /// Ventana de la actualización abierta.
    pub dialog_open: bool,
    /// Estado del visor de Markdown de las notas.
    pub notes_cache: egui_commonmark::CommonMarkCache,
}

impl Updater {
    /// Empieza a comprobar en segundo plano (si `enabled`) y borra el ejecutable viejo que haya quedado.
    pub fn start(ctx: &egui::Context, enabled: bool) -> Self {
        cleanup_old_exe();
        let state = Arc::new(Mutex::new(State::Idle));
        if enabled {
            let state = state.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                if let Ok(Some(release)) = check() {
                    *state.lock().unwrap() = State::Available(release);
                    ctx.request_repaint();
                }
            });
        }
        Self { state, cancel: Arc::new(AtomicBool::new(false)), dismissed: false, dialog_open: false, notes_cache: Default::default() }
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    /// Versión nueva para el botón de la barra superior.
    pub fn offered(&self) -> Option<Release> {
        if self.dismissed {
            return None;
        }
        match self.state() {
            State::Available(r) | State::Downloading { release: r, .. } | State::Failed { release: r, .. } => Some(r),
            State::Idle | State::Restart => None,
        }
    }

    /// Descarga, reemplaza el ejecutable y abre la versión nueva.
    pub fn install(&self, ctx: &egui::Context, release: Release) {
        self.cancel.store(false, Ordering::Relaxed);
        *self.state.lock().unwrap() = State::Downloading { release: release.clone(), done: 0, total: release.asset.size };
        let state = self.state.clone();
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = install(&release, &state, &cancel, &ctx);
            *state.lock().unwrap() = match result {
                Ok(()) => State::Restart,
                Err(_) if cancel.load(Ordering::Relaxed) => State::Available(release),
                Err(e) => State::Failed { release, error: format!("{e:#}") },
            };
            ctx.request_repaint();
        });
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Versión de este ejecutable (o la de `CATCUT_PRETEND_VERSION`, para probar).
pub fn current_version() -> String {
    std::env::var("CATCUT_PRETEND_VERSION").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
}

/// Las compilaciones de desarrollo comprueban, pero nunca reemplazan el ejecutable (sería el de `target/`).
pub fn can_self_update() -> bool {
    !cfg!(debug_assertions)
}

/// `Some` si la última release es más nueva que esta versión y ya tiene el ejecutable de esta plataforma.
fn check() -> anyhow::Result<Option<Release>> {
    let mut resp = setup::agent()
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .config()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .call()?;
    let text = resp.body_mut().with_config().limit(4 * 1024 * 1024).read_to_string()?;
    let api: ApiRelease = serde_json::from_str(&text)?;
    Ok(pick_release(api, &current_version(), &setup::platform()))
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// "sha256:<hex>" (GitHub lo calcula para los archivos subidos desde mediados de 2025).
    #[serde(default)]
    digest: Option<String>,
}

fn pick_release(api: ApiRelease, current: &str, platform: &str) -> Option<Release> {
    if api.draft || api.prerelease {
        return None;
    }
    let version = api.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    if !is_newer(&version, current) {
        return None;
    }
    let stem = format!("catcut-v{version}-{platform}");
    let asset = api.assets.into_iter().find(|a| a.name == stem || a.name == format!("{stem}.exe"))?;
    if !asset.browser_download_url.starts_with("https://") {
        return None;
    }
    let page = if api.html_url.starts_with("https://github.com/") { api.html_url } else { RELEASES_PAGE.into() };
    Some(Release {
        version,
        notes: linkify(api.body.unwrap_or_default().trim()),
        page,
        asset: Asset {
            name: asset.name,
            url: asset.browser_download_url,
            size: asset.size,
            sha256: asset.digest.and_then(|d| d.strip_prefix("sha256:").map(str::to_string)),
        },
    })
}

/// Convierte las URL sueltas en enlaces (`<url>`): CommonMark solo enlaza las que van entre `<>` o
/// en `[texto](url)`, y las notas que genera GitHub traen URL sueltas ("Full Changelog: https://…").
fn linkify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("https://") {
        let (before, from) = rest.split_at(i);
        out.push_str(before);
        let end = from.find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '\'')).unwrap_or(from.len());
        // Un punto o una coma al final son de la frase, no de la URL.
        let url = from[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let quoted = before.ends_with(['(', '<', '[', '"', '\'', '`']);
        if quoted || url.len() <= "https://".len() {
            out.push_str(url);
        } else {
            out.push('<');
            out.push_str(url);
            out.push('>');
        }
        rest = &from[url.len()..];
    }
    out.push_str(rest);
    out
}

/// Números de una versión X.Y.Z (lo que va después de un "-" o "+" no cuenta).
fn version_parts(v: &str) -> Option<Vec<u64>> {
    let core = v.trim().split(['-', '+']).next()?;
    core.split('.').map(|p| p.parse().ok()).collect()
}

/// `true` si `candidate` es mayor que `current`, número por número (1.0.10 > 1.0.9).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (version_parts(candidate), version_parts(current)) else { return false };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

fn install(release: &Release, state: &Mutex<State>, cancel: &AtomicBool, ctx: &egui::Context) -> anyhow::Result<()> {
    if !can_self_update() {
        bail!(tr!("update.err_dev_build"));
    }
    let exe = std::env::current_exe().context(tr!("update.err_no_exe"))?;
    let dir = exe.parent().context(tr!("update.err_no_exe"))?;
    // En la misma carpeta que el ejecutable: el cambio de nombre final no puede cruzar de disco.
    let part = dir.join("catcut.update.part");
    let asset = &release.asset;
    let result = (|| {
        let hash = setup::download(&asset.url, &part, asset.size, |done| {
            if let State::Downloading { done: d, .. } = &mut *state.lock().unwrap() {
                *d = done;
            }
            ctx.request_repaint();
            !cancel.load(Ordering::Relaxed)
        })
        .with_context(|| tr!("update.err_download", path = dir.display()))?;
        if let Some(expected) = &asset.sha256
            && !hash.eq_ignore_ascii_case(expected.trim())
        {
            bail!(tr!("update.err_hash"));
        }
        replace_exe(&exe, &part)?;
        Ok(())
    })();
    let _ = fs::remove_file(&part);
    result?;
    // Se abre la versión nueva con los mismos argumentos; esta se cierra al ver `State::Restart`.
    std::process::Command::new(&exe).args(std::env::args_os().skip(1)).spawn().context(tr!("update.err_restart"))?;
    Ok(())
}

fn old_exe_path(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// Pone `new` en el lugar de `exe`; si algo falla, deja el ejecutable como estaba.
fn replace_exe(exe: &Path, new: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(new, fs::Permissions::from_mode(0o755))?;
    }
    let old = old_exe_path(exe);
    let _ = fs::remove_file(&old);
    fs::rename(exe, &old).with_context(|| tr!("update.err_replace", path = exe.display()))?;
    if let Err(e) = fs::rename(new, exe) {
        let _ = fs::rename(&old, exe);
        return Err(e).with_context(|| tr!("update.err_replace", path = exe.display()));
    }
    Ok(())
}

/// Borra el ejecutable que dejó la última actualización. La versión vieja puede tardar un momento
/// en cerrarse, así que se reintenta unos segundos en segundo plano.
fn cleanup_old_exe() {
    let Ok(exe) = std::env::current_exe() else { return };
    let old = old_exe_path(&exe);
    if !old.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..20 {
            if fs::remove_file(&old).is_ok() || !old.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// Abre una página de GitHub en el navegador.
pub fn open_page(url: &str) {
    if !url.starts_with("https://github.com/") {
        return;
    }
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_by_number() {
        assert!(is_newer("1.0.4", "1.0.3"));
        assert!(is_newer("1.0.10", "1.0.9"));
        assert!(is_newer("2.0", "1.9.9"));
        assert!(is_newer("1.1.0", "1.0.3-beta"));
        assert!(!is_newer("1.0.3", "1.0.3"));
        assert!(!is_newer("1.0.2", "1.0.3"));
        assert!(!is_newer("abc", "1.0.3"));
    }

    const SAMPLE: &str = r#"{
        "tag_name": "v1.0.4",
        "html_url": "https://github.com/MattyHD0/catcut/releases/tag/v1.0.4",
        "body": "Novedades\n",
        "draft": false,
        "prerelease": false,
        "assets": [
            {"name": "catcut-v1.0.4-linux-x86_64", "browser_download_url": "https://github.com/x/linux", "size": 10, "digest": null},
            {"name": "catcut-v1.0.4-windows-x86_64.exe", "browser_download_url": "https://github.com/x/win.exe", "size": 20, "digest": "sha256:abcd"}
        ]
    }"#;

    fn sample() -> ApiRelease {
        serde_json::from_str(SAMPLE).unwrap()
    }

    #[test]
    fn linkify_wraps_only_bare_urls() {
        assert_eq!(
            linkify("**Full Changelog**: https://github.com/a/b/compare/v1...v2"),
            "**Full Changelog**: <https://github.com/a/b/compare/v1...v2>"
        );
        assert_eq!(linkify("by @x in https://github.com/a/pull/3."), "by @x in <https://github.com/a/pull/3>.");
        assert_eq!(linkify("[pr](https://github.com/a/pull/3)"), "[pr](https://github.com/a/pull/3)");
        assert_eq!(linkify("<https://x.y>"), "<https://x.y>");
        assert_eq!(linkify("sin enlaces"), "sin enlaces");
    }

    #[test]
    fn picks_the_asset_of_the_platform() {
        let r = pick_release(sample(), "1.0.3", "windows-x86_64").unwrap();
        assert_eq!(r.version, "1.0.4");
        assert_eq!(r.notes, "Novedades");
        assert_eq!(r.asset.url, "https://github.com/x/win.exe");
        assert_eq!(r.asset.size, 20);
        assert_eq!(r.asset.sha256.as_deref(), Some("abcd"));
        let linux = pick_release(sample(), "1.0.3", "linux-x86_64").unwrap();
        assert_eq!(linux.asset.sha256, None);
    }

    #[test]
    fn nothing_when_up_to_date_or_not_uploaded_yet() {
        assert!(pick_release(sample(), "1.0.4", "windows-x86_64").is_none());
        assert!(pick_release(sample(), "1.0.3", "macos-aarch64").is_none());
        let mut pre = sample();
        pre.prerelease = true;
        assert!(pick_release(pre, "1.0.3", "windows-x86_64").is_none());
    }

    #[test]
    fn replaces_and_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("catcut_update_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("catcut.exe");
        let new = dir.join("catcut.update.part");
        fs::write(&exe, "viejo").unwrap();
        fs::write(&new, "nuevo").unwrap();
        replace_exe(&exe, &new).unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "nuevo");
        assert_eq!(fs::read_to_string(old_exe_path(&exe)).unwrap(), "viejo");
        assert!(!new.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
