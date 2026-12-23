# Languages and translating

Rusted DE speaks English, Spanish, French, German, Brazilian Portuguese, Russian,
Simplified Chinese, Japanese, Hebrew and Yiddish.

> **Please help.** The translations were written without native speakers checking them.
> Expect mistakes, most of all in Yiddish. Corrections are very welcome.

## Correcting a translation

All texts of a language are in one file, for example `lang/fr.po`. Any text editor or
a program such as Poedit can change it.

- Keep `{}` and `{n}`; the program puts a name or number there.
- Texts with `msgid_plural` have one line for each plural form of the language.
- Buttons and menu entries should be short: there is little room on small screens.

Then run `tools/translations.py --check`, which finds missing texts and placeholders
that do not match.

## Adding a language

1. `tools/translations.py --add nl` makes `lang/nl.po`. Translate it.
2. Add a line to `LANGUAGES` in `crates/rde-common/src/locale.rs`. The last value says
   whether the language is written from right to left.
3. Add the language to the `.desktop` files and the polkit policy in `data/`.

## Right to left

Hebrew and Yiddish mirror the whole layout. Slint does not do this by itself, so rows
in `.slint` files number their children:

```slint
HorizontalLayout {
    Icon  { layout-order: Theme.rtl ? 2 : 1; }
    Label { layout-order: Theme.rtl ? 1 : 2; }
}
```

Use `Theme.start` and `Theme.end` instead of `left` and `right`. Arrows that mean
"back" or "next" set `directional: true`. File paths and terminal cells stay left to
right.
