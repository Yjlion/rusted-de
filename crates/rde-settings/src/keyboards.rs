//! Names of the keyboard layouts, from the XKB rules.

use std::fs;

const RULES: &str = "/usr/share/X11/xkb/rules/base.lst";

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub code: String,
    pub name: String,
    pub variants: Vec<(String, String)>,
}

pub fn all() -> Vec<Layout> {
    parse(&fs::read_to_string(RULES).unwrap_or_default())
}

fn parse(text: &str) -> Vec<Layout> {
    let mut layouts: Vec<Layout> = Vec::new();
    let mut section = "";
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('!') {
            section = name.trim();
            continue;
        }
        let Some((code, name)) = line.trim().split_once(char::is_whitespace) else { continue };
        let name = name.trim();
        match section {
            "layout" if code != "custom" => {
                layouts.push(Layout { code: code.into(), name: name.into(), variants: Vec::new() })
            }
            "variant" => {
                let Some((layout, name)) = name.split_once(':') else { continue };
                if let Some(layout) = layouts.iter_mut().find(|l| l.code == layout) {
                    layout.variants.push((code.into(), name.trim().into()));
                }
            }
            _ => {}
        }
    }
    layouts.sort_by_key(|l| l.name.to_lowercase());
    layouts
}

/// `us(intl)` to the name of the variant.
pub fn name(code: &str, layouts: &[Layout]) -> String {
    let (layout, variant) = code.split_once('(').unwrap_or((code, ""));
    let variant = variant.trim_end_matches(')');
    let Some(layout) = layouts.iter().find(|l| l.code == layout) else { return code.into() };
    let variant = layout.variants.iter().find(|(code, _)| code == variant);
    variant.map_or(&layout.name, |(_, name)| name).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        let layouts = parse(
            "! model\n  pc101  Generic\n\n! layout\n  us   English (US)\n  il   Hebrew\n  custom A\n\n\
             ! variant\n  intl  us: English (US, intl.)\n  phonetic  il: Hebrew (phonetic)\n",
        );
        assert_eq!(layouts.len(), 2);
        assert_eq!(name("us(intl)", &layouts), "English (US, intl.)");
        assert_eq!(name("il", &layouts), "Hebrew");
        assert_eq!(name("xx", &layouts), "xx");
    }
}
