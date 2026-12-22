//! Keyboard shortcuts for people who type in Cyrillic or Hebrew: the key where
//! `C` is printed gives `с` or `ב` there, but Ctrl+C should still copy.

const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,./";
const RUSSIAN: &str = "йцукенгшщзхъфывапролджэячсмитьбю.";
const HEBREW: &str = "/'קראטוןםפ][שדגכעיחלךף,זסבהנמצתץ.";

/// The Latin lower-case letter on the pressed key. Everything else is unchanged.
pub fn latin(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut chars = lower.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return lower };
    // Punctuation is ambiguous between the layouts, letters are not.
    if c.is_ascii() || !c.is_alphabetic() {
        return lower;
    }
    [RUSSIAN, HEBREW]
        .iter()
        .find_map(|layout| LATIN.chars().nth(layout.chars().position(|l| l == c)?))
        .map_or(lower, String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_key() {
        for layout in [RUSSIAN, HEBREW] {
            assert_eq!(layout.chars().count(), LATIN.chars().count());
        }
        for (typed, key) in [("С", "c"), ("ב", "c"), ("м", "v"), ("ה", "v"), ("C", "c"), ("é", "é")]
        {
            assert_eq!(latin(typed), key);
        }
    }
}
