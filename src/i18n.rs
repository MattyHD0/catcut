//! Idiomas de la interfaz.
//!
//! Cada idioma es un archivo `lang/<código>.lang` con líneas `clave = texto`. Los de la carpeta `lang/`
//! del proyecto van incrustados en el ejecutable; además, al arrancar se leen los `*.lang` de una
//! carpeta `lang` junto al ejecutable, para añadir idiomas (o corregir textos) sin recompilar.
//!
//! Formato del archivo:
//! - `@code = xx` y `@name = Nombre` identifican el idioma (obligatorios).
//! - `clave = texto`; el texto puede llevar `\n` (salto de línea) y `{nombre}` para los valores
//!   que se rellenan con `tr!("clave", nombre = valor)`.
//! - Las líneas vacías y las que empiezan con `#` se ignoran.
//!
//! Una clave que falta en un idioma se toma del inglés (el idioma de referencia) y, si tampoco
//! está, se muestra la clave tal cual.

use std::collections::HashMap;
use std::fmt::Display;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Idiomas incluidos en el ejecutable. El primero es el de referencia y el de arranque.
const BUILTIN: &[&str] = &[include_str!("../lang/en.lang"), include_str!("../lang/es.lang")];

pub struct Language {
    pub code: String,
    pub name: String,
    texts: HashMap<String, &'static str>,
}

static LANGUAGES: OnceLock<Vec<Language>> = OnceLock::new();
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// Todos los idiomas disponibles: los incluidos y los de la carpeta `lang` junto al ejecutable.
pub fn languages() -> &'static [Language] {
    LANGUAGES.get_or_init(|| {
        let mut langs: Vec<Language> = BUILTIN.iter().filter_map(|text| parse(text)).collect();
        let dir = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("lang")));
        for lang in dir.as_deref().map(read_dir).unwrap_or_default() {
            match langs.iter_mut().find(|l| l.code == lang.code) {
                // Mismo código que uno incluido: sus textos reemplazan a los de fábrica.
                Some(existing) => {
                    existing.name = lang.name;
                    existing.texts.extend(lang.texts);
                }
                None => langs.push(lang),
            }
        }
        langs
    })
}

fn read_dir(dir: &Path) -> Vec<Language> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lang")))
        .collect();
    paths.sort();
    paths.iter().filter_map(|p| std::fs::read_to_string(p).ok()).filter_map(|t| parse(&t)).collect()
}

/// Lee un archivo `.lang`. `None` si le falta `@code` o `@name`.
fn parse(text: &str) -> Option<Language> {
    let mut code = None;
    let mut name = None;
    let mut texts = HashMap::new();
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), unescape(value.trim()));
        match key {
            "@code" => code = Some(value.to_lowercase()),
            "@name" => name = Some(value),
            // Los textos viven lo que la app: se guardan una sola vez al arrancar.
            _ => {
                texts.insert(key.to_string(), &*Box::leak(value.into_boxed_str()));
            }
        }
    }
    Some(Language { code: code?, name: name?, texts })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Idioma activo.
pub fn current() -> &'static Language {
    let langs = languages();
    &langs[CURRENT.load(Ordering::Relaxed).min(langs.len() - 1)]
}

/// Cambia de idioma por código (`es`, `en`…). Un código desconocido no cambia nada.
pub fn set(code: &str) {
    if let Some(i) = languages().iter().position(|l| l.code.eq_ignore_ascii_case(code)) {
        CURRENT.store(i, Ordering::Relaxed);
    }
}

/// Elige el idioma al arrancar: el guardado en las preferencias o, si no hay (o ya no existe),
/// el de referencia (inglés).
pub fn init(saved: Option<&str>) {
    CURRENT.store(0, Ordering::Relaxed);
    if let Some(code) = saved {
        set(code);
    }
}

/// Texto de una clave en el idioma activo.
pub fn t(key: &'static str) -> &'static str {
    let langs = languages();
    current().texts.get(key).or_else(|| langs[0].texts.get(key)).copied().unwrap_or(key)
}

/// Rellena los `{nombre}` de un texto.
pub fn fill(text: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = text.to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

/// `tr!("clave")` da el texto en el idioma activo (`&'static str`);
/// `tr!("clave", n = valor, …)` además rellena los `{n}` (y da un `String`).
macro_rules! tr {
    ($key:literal) => {
        $crate::i18n::t($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::fill($crate::i18n::t($key), &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> Vec<String> {
        let mut k: Vec<String> = parse(text).unwrap().texts.into_keys().collect();
        k.sort();
        k
    }

    #[test]
    fn builtin_languages_have_the_same_keys() {
        let reference = keys(BUILTIN[0]);
        for text in &BUILTIN[1..] {
            let lang = parse(text).unwrap();
            let k = keys(text);
            let missing: Vec<_> = reference.iter().filter(|x| !k.contains(x)).collect();
            let extra: Vec<_> = k.iter().filter(|x| !reference.contains(x)).collect();
            assert!(missing.is_empty() && extra.is_empty(), "{}: faltan {missing:?}, sobran {extra:?}", lang.code);
        }
    }

    #[test]
    fn placeholders_match_between_languages() {
        let names = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}')).map(|(n, _)| n.to_string()).collect();
            v.sort();
            v
        };
        let reference = parse(BUILTIN[0]).unwrap();
        for text in &BUILTIN[1..] {
            let lang = parse(text).unwrap();
            for (key, value) in &reference.texts {
                if let Some(other) = lang.texts.get(key) {
                    assert_eq!(names(value), names(other), "{}: {key}", lang.code);
                }
            }
        }
    }

    #[test]
    fn parses_format() {
        let l = parse("# comentario\n@code = XX\n@name = Prueba\na.b = Hola {n}\\nadiós\nc = x = y\n").unwrap();
        assert_eq!(l.code, "xx");
        assert_eq!(l.texts["a.b"], "Hola {n}\nadiós");
        assert_eq!(l.texts["c"], "x = y");
        assert!(parse("a = b").is_none());
        assert_eq!(fill(l.texts["a.b"], &[("n", &3)]), "Hola 3\nadiós");
    }
}
