//! Draws one row of cells into an RGB picture.

use crate::font::{Fonts, Metrics};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};

type Pixel = slint::Rgb8Pixel;

pub struct Palette {
    base: [Rgb; 16],
    pub foreground: Rgb,
    pub background: Rgb,
    selection: Rgb,
}

const fn rgb(value: u32) -> Rgb {
    Rgb { r: (value >> 16) as u8, g: (value >> 8) as u8, b: value as u8 }
}

impl Palette {
    pub fn new(dark: bool, accent: [u8; 3]) -> Self {
        let accent = Rgb { r: accent[0], g: accent[1], b: accent[2] };
        let (base, foreground, background) = if dark {
            (
                [
                    0x2a2d31, 0xe5695e, 0x7fb069, 0xe0b050, 0x6aa3d8, 0xb98ad0, 0x5fb8b0, 0xcfd4d8,
                    0x6b7378, 0xff8a80, 0x9fd089, 0xf5cb74, 0x8cc0f0, 0xd3a8e8, 0x82d5cd, 0xffffff,
                ],
                0xdde2e5,
                0x1b1d1f,
            )
        } else {
            (
                [
                    0x1d2124, 0xb3261e, 0x2f6f2b, 0x8a5a00, 0x1f5fa8, 0x7b3fa0, 0x0f6f69, 0x8a9298,
                    0x5a6268, 0xc93a30, 0x3b8636, 0x9d6a00, 0x2a72c4, 0x9250b8, 0x16857e, 0x3d4247,
                ],
                0x1d2124,
                0xfbfcfc,
            )
        };
        let background = rgb(background);
        Self {
            base: base.map(rgb),
            foreground: rgb(foreground),
            selection: mix(background, accent, 110),
            background,
        }
    }

    pub fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        let index = match color {
            Color::Spec(rgb) => return rgb,
            Color::Named(name) => name as usize,
            Color::Indexed(index) => index as usize,
        };
        overrides[index].unwrap_or_else(|| self.index(index))
    }

    pub fn index(&self, index: usize) -> Rgb {
        match index {
            0..=15 => self.base[index],
            16..=231 => {
                let level = |n: usize| if n == 0 { 0 } else { (55 + 40 * n) as u8 };
                let n = index - 16;
                Rgb { r: level(n / 36), g: level(n / 6 % 6), b: level(n % 6) }
            }
            232..=255 => {
                let grey = (8 + 10 * (index - 232)) as u8;
                Rgb { r: grey, g: grey, b: grey }
            }
            _ if index == NamedColor::Background as usize => self.background,
            _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                .contains(&index) =>
            {
                let normal = self.base[index - NamedColor::DimBlack as usize];
                mix(self.background, normal, 170)
            }
            _ if index == NamedColor::DimForeground as usize => {
                mix(self.background, self.foreground, 170)
            }
            _ => self.foreground,
        }
    }
}

/// `amount` of 255 gives `top`.
fn mix(bottom: Rgb, top: Rgb, amount: u8) -> Rgb {
    let channel = |b: u8, t: u8| {
        ((b as u32 * (255 - amount as u32) + t as u32 * amount as u32 + 127) / 255) as u8
    };
    Rgb { r: channel(bottom.r, top.r), g: channel(bottom.g, top.g), b: channel(bottom.b, top.b) }
}

pub struct Row<'a> {
    pub line: Line,
    pub cells: &'a alacritty_terminal::grid::Row<Cell>,
    pub columns: usize,
    pub selection: Option<SelectionRange>,
    /// Column and shape, if the cursor is on this row.
    pub cursor: Option<(usize, CursorShape)>,
    pub colors: &'a Colors,
}

/// `pixels` holds `columns * width` by `height` pixels.
pub fn paint(row: &Row, palette: &Palette, fonts: &mut Fonts, pixels: &mut [Pixel]) {
    let Metrics { width, height, .. } = fonts.metrics;
    let stride = row.columns * width;
    // Backgrounds first: glyphs may reach into the neighbouring cell.
    let mut inks = Vec::with_capacity(row.columns);
    for column in 0..row.columns {
        let cell = &row.cells[Column(column)];
        let mut fg = cell.fg;
        if cell.flags.contains(Flags::BOLD)
            && let Color::Named(name) = fg
        {
            fg = Color::Named(name.to_bright());
        }
        let mut fg = palette.resolve(fg, row.colors);
        let mut bg = palette.resolve(cell.bg, row.colors);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.contains(Flags::DIM) {
            fg = mix(bg, fg, 170);
        }
        if row.selection.is_some_and(|s| s.contains(Point::new(row.line, Column(column)))) {
            bg = palette.selection;
        }
        let cursor = row.cursor.filter(|(at, _)| {
            *at == column || (*at + 1 == column && cell.flags.contains(Flags::WIDE_CHAR_SPACER))
        });
        if let Some((_, CursorShape::Block)) = cursor {
            (fg, bg) = (palette.background, palette.foreground);
        }
        inks.push(fg);
        fill(pixels, stride, column * width, 0, width, height, bg);
    }

    for (column, &ink) in inks.iter().enumerate() {
        let cell = &row.cells[Column(column)];
        let cells = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        let x = column * width;
        let hidden = Flags::HIDDEN | Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        if !cell.flags.intersects(hidden) {
            let bold = cell.flags.contains(Flags::BOLD);
            let italic = cell.flags.contains(Flags::ITALIC);
            let marks = cell.zerowidth().unwrap_or_default();
            for c in std::iter::once(&cell.c).chain(marks).copied() {
                if c > ' ' {
                    draw(pixels, stride, x, c, bold, italic, ink, fonts);
                }
            }
        }
        let thick = fonts.metrics.line;
        let below = (fonts.metrics.baseline as usize + thick).min(height - thick);
        if cell.flags.intersects(Flags::ALL_UNDERLINES) {
            fill(pixels, stride, x, below, width, thick, ink);
        }
        if cell.flags.contains(Flags::DOUBLE_UNDERLINE) && below >= 2 * thick {
            fill(pixels, stride, x, below - 2 * thick, width, thick, ink);
        }
        if cell.flags.contains(Flags::STRIKEOUT) {
            fill(pixels, stride, x, fonts.metrics.baseline as usize * 2 / 3, width, thick, ink);
        }
        let Some((at, shape)) = row.cursor else { continue };
        if at != column {
            continue;
        }
        let color = palette.foreground;
        let (w, t) = ((width * cells).min(stride - x), thick.max(1));
        match shape {
            CursorShape::Beam => fill(pixels, stride, x, 0, 2 * t, height, color),
            CursorShape::Underline => fill(pixels, stride, x, height - 2 * t, w, 2 * t, color),
            CursorShape::HollowBlock => {
                fill(pixels, stride, x, 0, w, t, color);
                fill(pixels, stride, x, height - t, w, t, color);
                fill(pixels, stride, x, 0, t, height, color);
                fill(pixels, stride, x + w - t, 0, t, height, color);
            }
            CursorShape::Block | CursorShape::Hidden => {}
        }
    }
}

fn fill(pixels: &mut [Pixel], stride: usize, x: usize, y: usize, w: usize, h: usize, color: Rgb) {
    let color = Pixel { r: color.r, g: color.g, b: color.b };
    for row in pixels.chunks_exact_mut(stride).skip(y).take(h) {
        row[x..(x + w).min(stride)].fill(color);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    pixels: &mut [Pixel],
    stride: usize,
    x: usize,
    c: char,
    bold: bool,
    italic: bool,
    ink: Rgb,
    fonts: &mut Fonts,
) {
    let Some(glyph) = fonts.glyph(c, bold, italic) else { return };
    let rows = pixels.len() / stride;
    for gy in 0..glyph.height {
        let y = fonts.metrics.baseline - glyph.top + gy as i32;
        if y < 0 || y as usize >= rows {
            continue;
        }
        let line = &mut pixels[y as usize * stride..][..stride];
        for gx in 0..glyph.width {
            let alpha = glyph.coverage[gy * glyph.width + gx];
            let px = x as i32 + glyph.left + gx as i32;
            if alpha == 0 || px < 0 || px as usize >= stride {
                continue;
            }
            let p = &mut line[px as usize];
            let mixed = mix(Rgb { r: p.r, g: p.g, b: p.b }, ink, alpha);
            *p = Pixel { r: mixed.r, g: mixed.g, b: mixed.b };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_table() {
        let palette = Palette::new(true, [255, 0, 0]);
        assert_eq!(palette.index(16), rgb(0x000000));
        assert_eq!(palette.index(196), rgb(0xff0000));
        assert_eq!(palette.index(231), rgb(0xffffff));
        assert_eq!(palette.index(244), rgb(0x808080));
        assert_eq!(palette.index(NamedColor::Background as usize), palette.background);
        assert_eq!(mix(rgb(0), rgb(0xffffff), 255), rgb(0xffffff));
    }
}
