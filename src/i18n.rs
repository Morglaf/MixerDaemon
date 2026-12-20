//! Catalogues FR / EN / ES / DE. `language = auto` suit la langue UI Windows.

use crate::config::LanguagePreference;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
    Es,
    De,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::Fr => "fr",
            Self::En => "en",
            Self::Es => "es",
            Self::De => "de",
        }
    }
}

struct Catalog {
    lang: Lang,
    strings: HashMap<String, String>,
}

static CATALOG: OnceLock<RwLock<Catalog>> = OnceLock::new();

fn catalog() -> &'static RwLock<Catalog> {
    CATALOG.get_or_init(|| {
        RwLock::new(Catalog {
            lang: Lang::En,
            strings: load_map(Lang::En),
        })
    })
}

pub fn init(preference: LanguagePreference) {
    set_language(preference);
}

pub fn set_language(preference: LanguagePreference) {
    let lang = resolve(preference);
    if let Ok(mut guard) = catalog().write() {
        guard.lang = lang;
        guard.strings = load_map(lang);
    }
}

pub fn current_lang() -> Lang {
    catalog()
        .read()
        .ok()
        .map(|g| g.lang)
        .unwrap_or(Lang::En)
}

pub fn t(key: &str) -> String {
    catalog()
        .read()
        .ok()
        .and_then(|g| g.strings.get(key).cloned())
        .unwrap_or_else(|| key.to_string())
}

pub fn tf(key: &str, args: &[(&str, &str)]) -> String {
    let mut out = t(key);
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

pub fn resolve(preference: LanguagePreference) -> Lang {
    match preference {
        LanguagePreference::Fr => Lang::Fr,
        LanguagePreference::En => Lang::En,
        LanguagePreference::Es => Lang::Es,
        LanguagePreference::De => Lang::De,
        LanguagePreference::Auto => windows_ui_lang(),
    }
}

fn windows_ui_lang() -> Lang {
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::GetUserDefaultUILanguage;
        let langid = unsafe { GetUserDefaultUILanguage() };
        match langid & 0x3FF {
            0x0C => Lang::Fr,
            0x0A => Lang::Es,
            0x07 => Lang::De,
            _ => Lang::En,
        }
    }
    #[cfg(not(windows))]
    {
        Lang::En
    }
}

fn load_map(lang: Lang) -> HashMap<String, String> {
    let raw = match lang {
        Lang::Fr => include_str!("../locales/fr.json"),
        Lang::En => include_str!("../locales/en.json"),
        Lang::Es => include_str!("../locales/es.json"),
        Lang::De => include_str!("../locales/de.json"),
    };
    let value: Value = serde_json::from_str(raw).unwrap_or(Value::Object(Default::default()));
    let mut map = HashMap::new();
    if let Value::Object(obj) = value {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k, s.to_string());
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_share_keys() {
        let fr = load_map(Lang::Fr);
        for lang in [Lang::En, Lang::Es, Lang::De] {
            let other = load_map(lang);
            for key in fr.keys() {
                assert!(other.contains_key(key), "clé {key} absente de {}", lang.code());
            }
        }
    }
}
