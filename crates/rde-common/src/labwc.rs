//! Generates the compositor configuration from ours, so there is one place to edit.

use crate::config::{Config, Magnifier, Theme, parse_color, write_atomic, write_private};
use crate::{locale, xdg};
use std::io;
use std::path::PathBuf;

/// Our cursor theme.
pub const CURSORS: &str = "RDE";

/// Keys that no keyboard has. The magnifier presses them, because the compositor has no
/// other way to be told: smaller until off, then larger as often as wanted.
pub const LENS_SMALLER: &str = "F34";
pub const LENS_LARGER: &str = "F35";

pub fn dir() -> PathBuf {
    xdg::config_home().join("rusted-de/labwc")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn yes(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

pub fn rc_xml(config: &Config) -> String {
    let input = &config.input;
    let font = config.appearance.font_size * 3 / 4;
    let binds = [
        ("W-Return", "rde-terminal"),
        ("W-e", "rde-files"),
        ("W-i", "rde-settings"),
        ("W-period", "rde-characters"),
        ("W-l", "rde-lock"),
        ("Print", "rde-screenshot screen"),
        ("S-Print", "rde-screenshot area"),
        ("A-Print", "rde-screenshot window"),
        // With some keyboards the kernel keeps Alt+Print for itself, as "SysRq".
        ("W-Print", "rde-screenshot window"),
        ("W-space", "rde-panel next-layout"),
        ("XF86AudioRaiseVolume", "rde-panel volume-up"),
        ("XF86AudioLowerVolume", "rde-panel volume-down"),
        ("XF86AudioMute", "rde-panel volume-mute"),
        ("XF86MonBrightnessUp", "rde-panel brightness-up"),
        ("XF86MonBrightnessDown", "rde-panel brightness-down"),
    ]
    .map(|(key, command)| {
        // The password may need another layout than the one in use.
        let locked = command.starts_with("rde-panel ");
        format!(
            "    <keybind key=\"{key}\" allowWhenLocked=\"{}\"><action name=\"Execute\" \
             command=\"{}\"/></keybind>\n",
            yes(locked),
            escape(command)
        )
    })
    .concat();
    // The lens is only there to look at, so it also works while the screen is locked.
    let lens = [
        ("W-equal", "ZoomIn"),
        ("W-plus", "ZoomIn"),
        ("W-KP_Add", "ZoomIn"),
        ("W-minus", "ZoomOut"),
        ("W-KP_Subtract", "ZoomOut"),
        ("W-0", "ToggleMagnify"),
        (LENS_LARGER, "ZoomIn"),
        (LENS_SMALLER, "ZoomOut"),
    ]
    .map(|(key, action)| {
        format!(
            "    <keybind key=\"{key}\" allowWhenLocked=\"yes\"><action name=\"{action}\"/></keybind>\n"
        )
    })
    .concat();
    format!(
        r#"<?xml version="1.0"?>
<!-- Written by RDE from config.toml; changes here are lost. -->
<labwc_config>
  <core><gap>0</gap><xwaylandPersistence>no</xwaylandPersistence></core>
  <theme>
    <name>RDE</name>
    <cornerRadius>4</cornerRadius>
    <font><name>sans</name><size>{font}</size></font>
  </theme>
  <placement><policy>cascade</policy></placement>
  <resize><drawContents>no</drawContents></resize>
  <keyboard>
    <default/>
    <repeatRate>{rate}</repeatRate>
    <repeatDelay>{delay}</repeatDelay>
    <keybind key="Super_L" onRelease="yes"><action name="Execute" command="rde-panel menu"/></keybind>
{binds}{lens}  </keyboard>
  <mouse><default/></mouse>
  <magnifier>
    <width>{width}</width><height>{height}</height>
    <initScale>{scale:.1}</initScale><increment>{step:.1}</increment><useFilter>yes</useFilter>
  </magnifier>
  <libinput>
    <device category="default">
      <pointerSpeed>{speed:.2}</pointerSpeed>
      <naturalScroll>{natural}</naturalScroll>
      <leftHanded>{left}</leftHanded>
      <tap>{tap}</tap>
    </device>
  </libinput>
</labwc_config>
"#,
        rate = input.repeat_rate,
        width = config.magnifier.width,
        height = config.magnifier.height,
        scale = config.magnifier.scale,
        step = Magnifier::STEP,
        delay = input.repeat_delay,
        speed = input.pointer_speed.clamp(-1.0, 1.0),
        natural = yes(input.natural_scroll),
        left = yes(input.left_handed),
        tap = yes(input.tap_to_click),
    )
}

/// XKB variables for one layout: `us(intl)` is layout `us` with variant `intl`.
pub fn xkb_environment(layout: &str) -> [(&'static str, String); 2] {
    let clean = |s: &str| {
        s.chars().filter(|c| c.is_ascii_alphanumeric() || "_-".contains(*c)).collect::<String>()
    };
    let (name, variant) = layout.split_once('(').unwrap_or((layout, ""));
    let name = clean(name);
    [
        ("XKB_DEFAULT_LAYOUT", if name.is_empty() { "us".into() } else { name }),
        ("XKB_DEFAULT_VARIANT", clean(variant)),
    ]
}

/// Which of the configured layouts is in use, for programs other than the panel.
pub fn current_layout(config: &Config) -> usize {
    let text = std::fs::read_to_string(dir().join("environment")).unwrap_or_default();
    layout_in(&text, &config.input.layouts)
}

fn layout_in(environment: &str, layouts: &[String]) -> usize {
    let value = |name: &str| {
        environment.lines().find_map(|l| l.split_once('=').filter(|(n, _)| *n == name))
    };
    let is_used = |layout: &String| {
        xkb_environment(layout)
            .iter()
            .all(|(name, wanted)| value(name).is_some_and(|(_, used)| used == wanted))
    };
    layouts.iter().position(is_used).unwrap_or(0)
}

/// What a button for the layout shows; empty if there is nothing to choose from.
pub fn layout_label(config: &Config, layout: usize) -> String {
    let layouts = &config.input.layouts;
    match layouts.get(layout) {
        Some(layout) if layouts.len() > 1 => {
            layout.split('(').next().unwrap_or_default().to_uppercase()
        }
        _ => String::new(),
    }
}

/// `layout` is an index into the configured keyboard layouts.
pub fn environment(config: &Config, layout: usize) -> String {
    let mut lines = vec![
        "XDG_CURRENT_DESKTOP=RDE:wlroots".to_string(),
        "XDG_SESSION_TYPE=wayland".into(),
        format!("XCURSOR_THEME={CURSORS}"),
        "XCURSOR_SIZE=24".into(),
        // Programs from Flatpak are found through these folders.
        format!("XDG_DATA_DIRS={}", xdg::data_dirs_with_flatpak()),
        "MOZ_ENABLE_WAYLAND=1".into(),
        "QT_QPA_PLATFORM=wayland;xcb".into(),
        format!("LANG={}", locale::current(config).posix),
    ];
    let layout = config.input.layouts.get(layout).map_or("us", String::as_str);
    lines.extend(xkb_environment(layout).map(|(name, value)| format!("{name}={value}")));
    lines.extend(config.proxy.variables().iter().map(|(name, value)| format!("{name}={value}")));
    lines.join("\n") + "\n"
}

pub fn theme(config: &Config) -> String {
    let accent = parse_color(&config.appearance.accent).unwrap_or([0xc8, 0x55, 0x3d]);
    let accent = format!("#{:02x}{:02x}{:02x}", accent[0], accent[1], accent[2]);
    let (title, inactive, text, dim) = match config.appearance.theme {
        Theme::Dark => ("#2a2d31", "#212326", "#eceff1", "#90979d"),
        Theme::Light => ("#e4e7ea", "#f1f3f4", "#1d2124", "#6b7378"),
    };
    format!(
        "border.width: 1\n\
         window.active.border.color: {accent}\n\
         window.inactive.border.color: {inactive}\n\
         window.active.title.bg.color: {title}\n\
         window.inactive.title.bg.color: {inactive}\n\
         window.active.label.text.color: {text}\n\
         window.inactive.label.text.color: {dim}\n\
         window.active.button.unpressed.image.color: {text}\n\
         window.inactive.button.unpressed.image.color: {dim}\n\
         window.label.text.justify: center\n\
         menu.items.bg.color: {title}\n\
         menu.items.text.color: {text}\n\
         menu.items.active.bg.color: {accent}\n\
         menu.items.active.text.color: #ffffff\n\
         osd.bg.color: {title}\n\
         osd.label.text.color: {text}\n\
         osd.border.color: {accent}\n\
         magnifier.border.width: 2\n\
         magnifier.border.color: {accent}\n"
    )
}

/// Writes everything labwc reads. It picks changes up on `SIGHUP`.
pub fn write(config: &Config, layout: usize) -> io::Result<()> {
    let dir = dir();
    write_atomic(&dir.join("rc.xml"), rc_xml(config).as_bytes())?;
    write_private(&dir.join("environment"), environment(config, layout).as_bytes())?;
    write_atomic(&dir.join("themerc-override"), theme(config).as_bytes())
}

/// Writes the configuration and asks the running compositor to reload it.
pub fn apply(config: &Config, layout: usize) -> io::Result<()> {
    write(config, layout)?;
    let pid = std::env::var("LABWC_PID").ok().and_then(|p| p.parse().ok());
    if let Some(pid) = pid.and_then(rustix::process::Pid::from_raw) {
        rustix::process::kill_process(pid, rustix::process::Signal::HUP)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_layouts() {
        let xkb = |layout| xkb_environment(layout).map(|(_, v)| v);
        assert_eq!(xkb("us(intl)"), ["us", "intl"]);
        assert_eq!(xkb("il"), ["il", ""]);
        assert_eq!(xkb(""), ["us", ""]);
        assert!(!xkb("us\nLD_PRELOAD=/x").iter().any(|v| v.contains(['\n', '/'])));
    }

    #[test]
    fn layout_in_use() {
        let mut config = Config::default();
        config.input.layouts = ["us", "us(intl)", "il"].map(String::from).to_vec();
        for i in 0..3 {
            assert_eq!(layout_in(&environment(&config, i), &config.input.layouts), i);
        }
        assert_eq!(layout_in("", &config.input.layouts), 0);
        assert_eq!(layout_label(&config, 1), "US");
        config.input.layouts.truncate(1);
        assert_eq!(layout_label(&config, 0), "");
    }

    #[test]
    fn values_are_escaped() {
        assert_eq!(escape("a<b & \"c\""), "a&lt;b &amp; &quot;c&quot;");
        let mut config = Config::default();
        config.appearance.accent = "#000000\nborder.width: 99".into();
        assert!(!theme(&config).contains("99"));
    }
}
