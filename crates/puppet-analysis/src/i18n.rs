//! Messages in English, or in French when the user's language is French.
//!
//! The language comes from, in order: `PUPPET_LS_LANG`, the `locale` an editor
//! sends to the language server, then `LC_ALL`, `LC_MESSAGES` and `LANG`.
//! Everything that is not French is English.

use std::sync::atomic::{AtomicU8, Ordering};

const UNKNOWN: u8 = 0;
const ENGLISH: u8 = 1;
const FRENCH: u8 = 2;

static LANGUAGE: AtomicU8 = AtomicU8::new(UNKNOWN);

/// Is a locale name such as `fr_FR.UTF-8`, `fr-CA` or `fr` French?
pub fn is_french(locale: &str) -> bool {
    let l = locale.trim().to_ascii_lowercase();
    l == "fr" || l.starts_with("fr_") || l.starts_with("fr-") || l.starts_with("fr.")
}

fn from_env(var: &str) -> Option<bool> {
    std::env::var(var).ok().filter(|v| !v.trim().is_empty() && v != "C" && v != "POSIX").map(|v| is_french(&v))
}

/// Should messages be in French?
pub fn french() -> bool {
    match LANGUAGE.load(Ordering::Relaxed) {
        ENGLISH => false,
        FRENCH => true,
        _ => {
            let fr = ["PUPPET_LS_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| from_env(v)).unwrap_or(false);
            set_french(fr);
            fr
        }
    }
}

/// Choose the language: the language server calls it with the `locale` of
/// the editor, unless `PUPPET_LS_LANG` is set.
pub fn set_locale(locale: &str) {
    if from_env("PUPPET_LS_LANG").is_none() {
        set_french(is_french(locale));
    }
}

fn set_french(fr: bool) {
    LANGUAGE.store(if fr { FRENCH } else { ENGLISH }, Ordering::Relaxed);
}

/// `tr!("English", "French")`: the text in the user's language, a `&str`.
#[macro_export]
macro_rules! tr {
    ($en:literal, $fr:literal) => {
        if $crate::i18n::french() { $fr } else { $en }
    };
}

/// `trf!("Unknown {name}", "{name} inconnu")`: like `format!`, in the user's
/// language.
#[macro_export]
macro_rules! trf {
    ($en:literal, $fr:literal) => {
        if $crate::i18n::french() { format!($fr) } else { format!($en) }
    };
    ($en:literal, $fr:literal, $($arg:tt)*) => {
        if $crate::i18n::french() { format!($fr, $($arg)*) } else { format!($en, $($arg)*) }
    };
}

#[cfg(test)]
mod tests {
    use super::is_french;

    #[test]
    fn french_locales() {
        for l in ["fr", "fr_FR.UTF-8", "fr-CA", "FR_be", "fr.UTF-8"] {
            assert!(is_french(l), "{l}");
        }
        for l in ["", "en_US.UTF-8", "C", "french", "de_DE", "frisian"] {
            assert!(!is_french(l), "{l}");
        }
    }
}
