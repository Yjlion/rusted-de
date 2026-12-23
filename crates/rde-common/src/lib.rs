pub mod battery;
pub mod config;
pub mod desktop;
pub mod greeter;
pub mod keys;
pub mod labwc;
pub mod locale;
pub mod look;
pub mod mime;
pub mod proxy;
pub mod sort;
pub mod time;
pub mod xdg;

pub use config::Config;

/// Prefix for messages on stderr, which `rde-session` keeps in the session log.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { eprintln!("{}: {}", env!("CARGO_PKG_NAME"), format_args!($($arg)*)) };
}

/// Fills the shared `Theme` global of a Slint component from the configuration
/// and selects its language.
#[macro_export]
macro_rules! apply_theme {
    ($component:expr, $theme:ty, $config:expr) => {{
        let config: &$crate::Config = $config;
        let language = $crate::locale::current(config);
        // English is the source text and has no bundle of its own.
        let bundle = if language.code == "en" { "" } else { language.code };
        if let Err(error) = slint::select_bundled_translation(bundle) {
            $crate::log!("no translation for {}: {error}", language.code);
        }
        let theme = slint::ComponentHandle::global::<$theme>($component);
        theme.set_dark(config.appearance.theme == $crate::config::Theme::Dark);
        theme.set_font_size(config.appearance.font_size as f32);
        theme.set_rtl(language.rtl);
        if let Some([r, g, b]) = $crate::config::parse_color(&config.appearance.accent) {
            theme.set_accent(slint::Color::from_rgb_u8(r, g, b));
        }
    }};
}
