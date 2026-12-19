//! Primera ejecución: descarga FFmpeg para este sistema.
//!
//! El manifiesto `dist/ffmpeg.json` va incluido en el ejecutable y lista un paquete por plataforma
//! con su URL, tamaño y huella SHA-256. Se descarga el que corresponde, se comprueba y se sacan solo
//! `ffmpeg` y `ffprobe` a la carpeta `bin/` junto al ejecutable, para que la app siga siendo portable.
//! Las URL tienen que ser permanentes y de una versión fija: si el archivo cambia, la huella no coincide.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::ffmpeg;

/// Manifiesto incluido al compilar. Para pruebas, o si un enlace dejara de funcionar, se puede usar
/// otro publicado en línea sin recompilar con la variable `CATCUT_MANIFEST_URL`.
const BUNDLED_MANIFEST: &str = include_str!("../dist/ffmpeg.json");

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    /// Versión de FFmpeg, solo para mostrarla.
    pub version: String,
    /// Licencia y enlace al código fuente de FFmpeg (aviso de la GPL).
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Paquete por plataforma, con claves como `windows-x86_64` o `macos-aarch64`.
    pub platforms: BTreeMap<String, Package>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Package {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Clave de esta plataforma en el manifiesto: sistema y arquitectura para los que se compiló la app.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Nombre legible de la plataforma, para los textos de la pantalla.
pub fn platform_label() -> String {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" if cfg!(target_os = "macos") => "Apple Silicon",
        "aarch64" => "ARM64",
        other => other,
    };
    format!("{os} {arch}")
}


#[derive(Clone, Debug)]
pub enum Phase {
    /// Leyendo un manifiesto en línea (solo con `CATCUT_MANIFEST_URL`).
    Checking,
    /// Hay un paquete para esta plataforma, listo para descargar.
    Ready { manifest: Manifest, package: Package },
    /// El manifiesto no trae nada para esta plataforma.
    Unsupported,
    Downloading { done: u64, total: u64 },
    Installing,
    Done,
    Failed(String),
}

/// Estado compartido con el hilo que descarga; la interfaz lo lee en cada cuadro.
pub struct Setup {
    phase: Arc<Mutex<Phase>>,
    cancel: Arc<AtomicBool>,
    /// El manifiesto se conserva para el aviso de licencia mientras se descarga.
    pub manifest: Option<Manifest>,
}

impl Setup {
    /// Prepara la pantalla: con el manifiesto incluido el botón de descarga está listo al instante.
    pub fn start(ctx: &egui::Context) -> Self {
        let setup = Self { phase: Arc::new(Mutex::new(Phase::Checking)), cancel: Arc::new(AtomicBool::new(false)), manifest: None };
        setup.check(ctx);
        setup
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().unwrap().clone()
    }

    /// Vuelve a mirar qué paquete descargar (también es el botón Reintentar).
    pub fn check(&self, ctx: &egui::Context) {
        let Ok(url) = std::env::var("CATCUT_MANIFEST_URL") else {
            *self.phase.lock().unwrap() = phase_for(bundled_manifest());
            return;
        };
        *self.phase.lock().unwrap() = Phase::Checking;
        let phase = self.phase.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            *phase.lock().unwrap() = phase_for(fetch_manifest(&url));
            ctx.request_repaint();
        });
    }

    pub fn download(&mut self, ctx: &egui::Context, manifest: Manifest, package: Package) {
        self.manifest = Some(manifest);
        self.cancel.store(false, Ordering::Relaxed);
        *self.phase.lock().unwrap() = Phase::Downloading { done: 0, total: package.size };
        let phase = self.phase.clone();
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = install(&package, &phase, &cancel, &ctx);
            let next = match result {
                Ok(()) => Phase::Done,
                Err(_) if cancel.load(Ordering::Relaxed) => Phase::Failed(tr!("setup.cancelled").into()),
                Err(e) => Phase::Failed(tr!("setup.install_failed", error = format!("{e:#}"))),
            };
            *phase.lock().unwrap() = next;
            ctx.request_repaint();
        });
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn agent() -> ureq::Agent {
    // Proveedor criptográfico de rustls para HTTPS; si ya está puesto, no pasa nada.
    // rustls lo marca obsoleto porque ring no trae cifrado post-cuántico; para bajar un paquete
    // público y comprobar su huella SHA-256 es suficiente, y evita depender de CMake al compilar.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .user_agent(concat!("CatCut/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn phase_for(manifest: anyhow::Result<Manifest>) -> Phase {
    match manifest {
        Ok(m) => match m.platforms.get(&platform()).cloned() {
            Some(package) => Phase::Ready { manifest: m, package },
            None => Phase::Unsupported,
        },
        Err(e) => Phase::Failed(tr!("setup.manifest_failed", error = format!("{e:#}"))),
    }
}

fn bundled_manifest() -> anyhow::Result<Manifest> {
    serde_json::from_str(BUNDLED_MANIFEST).context(tr!("setup.err_bundled_manifest"))
}

fn fetch_manifest(url: &str) -> anyhow::Result<Manifest> {
    let mut resp = agent().get(url).call()?;
    let text = resp.body_mut().with_config().limit(1024 * 1024).read_to_string()?;
    serde_json::from_str(&text).context(tr!("setup.err_manifest"))
}

/// Descarga, comprueba y extrae. Deja `ffmpeg` y `ffprobe` en la carpeta de instalación.
fn install(package: &Package, phase: &Mutex<Phase>, cancel: &AtomicBool, ctx: &egui::Context) -> anyhow::Result<()> {
    let dir = ffmpeg::install_dir().context(tr!("setup.err_no_dir"))?;
    let part = dir.join("ffmpeg-descarga.part");
    let result = (|| {
        let hash = download(&package.url, &part, package.size, |done| {
            *phase.lock().unwrap() = Phase::Downloading { done, total: package.size };
            ctx.request_repaint();
            !cancel.load(Ordering::Relaxed)
        })?;
        if !hash.eq_ignore_ascii_case(package.sha256.trim()) {
            bail!(tr!("setup.err_hash"));
        }
        *phase.lock().unwrap() = Phase::Installing;
        ctx.request_repaint();
        extract(&part, archive_kind(&package.url)?, &dir)
    })();
    let _ = fs::remove_file(&part);
    result?;
    ffmpeg::refresh();
    if ffmpeg::tools().is_none() {
        bail!(tr!("setup.err_not_found_after", dir = dir.display()));
    }
    Ok(())
}

/// Descarga `url` en `dest` y devuelve la huella SHA-256 en hexadecimal.
/// `progress` recibe los bytes leídos y devuelve `false` para cancelar.
pub(crate) fn download(url: &str, dest: &Path, expected: u64, mut progress: impl FnMut(u64) -> bool) -> anyhow::Result<String> {
    let mut resp = agent().get(url).call()?;
    let mut reader = resp.body_mut().with_config().limit(expected.max(1) + 1).reader();
    let mut out = BufWriter::new(File::create(dest).with_context(|| tr!("setup.err_create", path = dest.display()))?);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        done += n as u64;
        if !progress(done) {
            bail!("cancelado");
        }
    }
    out.flush()?;
    if done != expected {
        bail!(tr!("setup.err_incomplete", done = done, expected = expected));
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ArchiveKind {
    Zip,
    TarXz,
}

fn archive_kind(url: &str) -> anyhow::Result<ArchiveKind> {
    let name = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    if name.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else if name.ends_with(".tar.xz") {
        Ok(ArchiveKind::TarXz)
    } else {
        bail!(tr!("setup.err_format", url = url))
    }
}

/// Saca `ffmpeg` y `ffprobe` del paquete, estén en la carpeta que estén dentro de él.
fn extract(archive: &Path, kind: ArchiveKind, dir: &Path) -> anyhow::Result<()> {
    let wanted = [ffmpeg::FFMPEG, ffmpeg::FFPROBE];
    let mut found = Vec::new();
    let mut take = |name: &str, reader: &mut dyn Read| -> anyhow::Result<()> {
        let Some(&target) = wanted.iter().find(|w| name.eq_ignore_ascii_case(w)) else { return Ok(()) };
        if found.contains(&target) {
            return Ok(());
        }
        // Primero a un archivo temporal: si algo falla no queda un ejecutable a medias.
        let tmp = dir.join(format!("{target}.tmp"));
        let mut out = File::create(&tmp)?;
        io::copy(reader, &mut out)?;
        drop(out);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&tmp, dir.join(target))?;
        found.push(target);
        Ok(())
    };

    match kind {
        ArchiveKind::Zip => {
            let mut zip = zip::ZipArchive::new(File::open(archive)?).context(tr!("setup.err_zip"))?;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i)?;
                if entry.is_dir() {
                    continue;
                }
                let name = file_name(&entry.name()?);
                take(&name, &mut entry)?;
            }
        }
        ArchiveKind::TarXz => {
            // Se descomprime a un .tar temporal y luego se recorre.
            let tar_path = dir.join("ffmpeg-descarga.tar");
            let result = (|| -> anyhow::Result<()> {
                {
                    let mut input = BufReader::new(File::open(archive)?);
                    let mut out = BufWriter::new(File::create(&tar_path)?);
                    lzma_rs::xz_decompress(&mut input, &mut out).map_err(|e| anyhow::anyhow!(tr!("setup.err_tarxz", error = e)))?;
                    out.flush()?;
                }
                let mut tar = tar::Archive::new(File::open(&tar_path)?);
                for entry in tar.entries()? {
                    let mut entry = entry?;
                    if !entry.header().entry_type().is_file() {
                        continue;
                    }
                    let name = file_name(&entry.path()?.to_string_lossy());
                    take(&name, &mut entry)?;
                }
                Ok(())
            })();
            let _ = fs::remove_file(&tar_path);
            result?;
        }
    }
    for w in wanted {
        if !found.contains(&w) {
            bail!(tr!("setup.err_missing", file = w));
        }
    }
    Ok(())
}

/// Último componente de una ruta dentro del paquete (separadores `/` o `\`).
fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catcut_setup_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn platform_key_matches_manifest_format() {
        let p = platform();
        assert!(p.contains('-'));
        #[cfg(all(windows, target_arch = "x86_64"))]
        assert_eq!(p, "windows-x86_64");
    }

    #[test]
    fn bundled_manifest_is_valid() {
        let m = bundled_manifest().unwrap();
        assert!(!m.platforms.is_empty());
        assert!(m.source.is_some(), "el aviso de la GPL necesita el enlace al código fuente");
        for (key, p) in &m.platforms {
            assert!(key.contains('-'), "{key}");
            assert!(p.url.starts_with("https://"), "{key}: {}", p.url);
            assert!(archive_kind(&p.url).is_ok(), "{key}: {}", p.url);
            assert!(p.size > 0, "{key}");
            assert!(p.sha256.len() == 64 && p.sha256.chars().all(|c| c.is_ascii_hexdigit()), "{key}: {}", p.sha256);
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        assert!(m.platforms.contains_key(&platform()));
    }

    #[test]
    fn parses_manifest() {
        let m: Manifest = serde_json::from_str(
            r#"{"version":"8.1","license":"GPL v3","platforms":{"windows-x86_64":{"url":"https://x/a.zip","size":10,"sha256":"ab"}}}"#,
        )
        .unwrap();
        assert_eq!(m.version, "8.1");
        assert_eq!(m.platforms["windows-x86_64"].size, 10);
        assert!(m.source.is_none());
    }

    #[test]
    fn archive_kind_from_url() {
        assert_eq!(archive_kind("https://h/ffmpeg-win64.zip").unwrap(), ArchiveKind::Zip);
        assert_eq!(archive_kind("https://h/ffmpeg-linux64.tar.xz?x=1").unwrap(), ArchiveKind::TarXz);
        assert!(archive_kind("https://h/ffmpeg.7z").is_err());
    }

    #[test]
    fn hex_of_sha256() {
        assert_eq!(hex(&Sha256::digest(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn extracts_binaries_from_zip_in_subfolder() {
        let dir = temp_dir("zip");
        let archive = dir.join("p.zip");
        {
            let mut w = zip::ZipWriter::new(File::create(&archive).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            w.add_directory("ffmpeg-8.1/bin/", opts).unwrap();
            for (name, body) in [("ffmpeg-8.1/bin/".to_string() + ffmpeg::FFMPEG, "uno"), ("ffmpeg-8.1/bin/".to_string() + ffmpeg::FFPROBE, "dos"), ("ffmpeg-8.1/LICENSE".into(), "gpl")] {
                w.start_file(name, opts).unwrap();
                w.write_all(body.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        extract(&archive, ArchiveKind::Zip, &dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join(ffmpeg::FFMPEG)).unwrap(), "uno");
        assert_eq!(fs::read_to_string(dir.join(ffmpeg::FFPROBE)).unwrap(), "dos");
        assert!(!dir.join("LICENSE").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_binaries_from_tar_xz() {
        let dir = temp_dir("txz");
        let mut tar_bytes = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tar_bytes);
            for (name, body) in [(ffmpeg::FFMPEG, "uno"), (ffmpeg::FFPROBE, "dos")] {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(0o755);
                h.set_cksum();
                b.append_data(&mut h, format!("ffmpeg-8.1/{name}"), body.as_bytes()).unwrap();
            }
            b.finish().unwrap();
        }
        let archive = dir.join("p.tar.xz");
        let mut xz = Vec::new();
        lzma_rs::xz_compress(&mut &tar_bytes[..], &mut xz).unwrap();
        fs::write(&archive, xz).unwrap();
        extract(&archive, ArchiveKind::TarXz, &dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join(ffmpeg::FFPROBE)).unwrap(), "dos");
        assert!(!dir.join("ffmpeg-descarga.tar").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn package_without_ffprobe_is_an_error() {
        let dir = temp_dir("missing");
        let archive = dir.join("p.zip");
        {
            let mut w = zip::ZipWriter::new(File::create(&archive).unwrap());
            w.start_file(ffmpeg::FFMPEG, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"uno").unwrap();
            w.finish().unwrap();
        }
        let err = extract(&archive, ArchiveKind::Zip, &dir).unwrap_err().to_string();
        assert!(err.contains(ffmpeg::FFPROBE), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
