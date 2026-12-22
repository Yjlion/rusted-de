//! Languages the desktop ships.

use crate::Config;

pub struct Language {
    /// Directory name below `lang/`.
    pub code: &'static str,
    /// Name in the language itself.
    pub name: &'static str,
    /// Value for `LANG`.
    pub posix: &'static str,
    pub rtl: bool,
}

const fn language(
    code: &'static str,
    name: &'static str,
    posix: &'static str,
    rtl: bool,
) -> Language {
    Language { code, name, posix, rtl }
}

pub const LANGUAGES: &[Language] = &[
    language("en", "English", "en_US.UTF-8", false),
    language("es", "Español", "es_ES.UTF-8", false),
    language("fr", "Français", "fr_FR.UTF-8", false),
    language("de", "Deutsch", "de_DE.UTF-8", false),
    language("pt_BR", "Português (Brasil)", "pt_BR.UTF-8", false),
    language("ru", "Русский", "ru_RU.UTF-8", false),
    language("zh_CN", "简体中文", "zh_CN.UTF-8", false),
    language("ja", "日本語", "ja_JP.UTF-8", false),
    language("he", "עברית", "he_IL.UTF-8", true),
    language("yi", "ייִדיש", "yi_US.UTF-8", true),
];

/// Finds the best match for a POSIX locale name; English if there is none.
pub fn find(locale: &str) -> &'static Language {
    let base = locale.split(['.', '@']).next().unwrap_or_default();
    let short = base.split('_').next().unwrap_or_default();
    LANGUAGES
        .iter()
        .find(|l| l.code == base)
        .or_else(|| LANGUAGES.iter().find(|l| l.code.split('_').next() == Some(short)))
        .unwrap_or(&LANGUAGES[0])
}

pub fn from_environment() -> &'static Language {
    let value = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
    find(value.as_deref().unwrap_or_default())
}

pub fn current(config: &Config) -> &'static Language {
    if config.language.is_empty() { from_environment() } else { find(&config.language) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        assert_eq!(find("pt_BR.UTF-8").code, "pt_BR");
        assert_eq!(find("pt_PT").code, "pt_BR");
        assert_eq!(find("de_AT@euro").code, "de");
        assert_eq!(find("C.UTF-8").code, "en");
        assert_eq!(find("").code, "en");
        assert!(find("yi").rtl && find("he_IL").rtl);
    }
}
