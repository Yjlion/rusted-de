use slint::{SharedString, platform::Key};
use smithay_client_toolkit::seat::keyboard::Keysym;

/// Slint's text form of a key, or `None` for keys it does not know.
pub(crate) fn text(sym: Keysym, utf8: Option<String>) -> Option<SharedString> {
    let key = match sym {
        Keysym::BackSpace => Key::Backspace,
        Keysym::Tab | Keysym::KP_Tab => Key::Tab,
        Keysym::ISO_Left_Tab => Key::Backtab,
        Keysym::Return | Keysym::KP_Enter => Key::Return,
        Keysym::Escape => Key::Escape,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::Shift_L => Key::Shift,
        Keysym::Shift_R => Key::ShiftR,
        Keysym::Control_L => Key::Control,
        Keysym::Control_R => Key::ControlR,
        Keysym::Alt_L | Keysym::Alt_R => Key::Alt,
        Keysym::ISO_Level3_Shift => Key::AltGr,
        Keysym::Super_L => Key::Meta,
        Keysym::Super_R => Key::MetaR,
        Keysym::Up | Keysym::KP_Up => Key::UpArrow,
        Keysym::Down | Keysym::KP_Down => Key::DownArrow,
        Keysym::Left | Keysym::KP_Left => Key::LeftArrow,
        Keysym::Right | Keysym::KP_Right => Key::RightArrow,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
        Keysym::Menu => Key::Menu,
        _ => return utf8.filter(|t| !t.is_empty()).map(Into::into),
    };
    Some(key.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_keys_win_over_text() {
        let expected: SharedString = Key::Return.into();
        assert_eq!(text(Keysym::Return, Some("\r".into())), Some(expected));
        assert_eq!(text(Keysym::a, Some("a".into())), Some("a".into()));
        assert_eq!(text(Keysym::F35, None), None);
    }
}
