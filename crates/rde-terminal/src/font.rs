//! Glyphs as coverage bitmaps, cached per character and style.

use memmap2::Mmap;
use rde_common::log;
use std::collections::HashMap;
use std::fs::File;
use std::process::Command;
use std::rc::Rc;
use swash::scale::{Render, ScaleContext, Source, StrikeWith, image::Content};
use swash::zeno::Format;
use swash::{CacheKey, FontRef};

struct Face {
    data: Mmap,
    offset: u32,
    key: CacheKey,
}

impl Face {
    /// Asks fontconfig, which knows the user's preferences and all installed fonts.
    fn find(pattern: &str) -> Option<Self> {
        let output = Command::new("fc-match").args(["-f", "%{index}\n%{file}", pattern]).output();
        let output = output.map_err(|error| log!("fc-match: {error}")).ok()?;
        let text = String::from_utf8(output.stdout).ok()?;
        let (index, path) = text.split_once('\n')?;
        // SAFETY: font files are replaced by rename when packages are updated,
        // so the mapped file itself does not change.
        let data = unsafe { Mmap::map(&File::open(path).ok()?).ok()? };
        // The upper half of the index selects a variable font instance.
        let index = index.parse::<usize>().unwrap_or(0) & 0xffff;
        let font = FontRef::from_index(&data, index)?;
        let (offset, key) = (font.offset, font.key);
        Some(Self { data, offset, key })
    }

    fn font(&self) -> FontRef<'_> {
        FontRef { data: &self.data, offset: self.offset, key: self.key }
    }
}

pub struct Glyph {
    pub left: i32,
    /// Distance of the top edge above the baseline.
    pub top: i32,
    pub width: usize,
    pub height: usize,
    pub coverage: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub width: usize,
    pub height: usize,
    pub baseline: i32,
    pub line: usize,
}

type GlyphKey = (char, bool, bool);

pub struct Fonts {
    /// Regular, bold, italic, bold italic.
    faces: [Option<Rc<Face>>; 4],
    /// Fonts for characters the main one lacks, by block of 256 characters.
    fallbacks: HashMap<u32, Option<Rc<Face>>>,
    context: ScaleContext,
    glyphs: HashMap<GlyphKey, Option<Rc<Glyph>>>,
    size: f32,
    pub metrics: Metrics,
}

impl Fonts {
    pub fn new(size: f32) -> Option<Self> {
        let faces = ["", ":bold", ":italic", ":bold:italic"]
            .map(|style| Face::find(&format!("monospace{style}")).map(Rc::new));
        let regular = faces[0].clone()?;
        let mut fonts = Self {
            faces,
            fallbacks: HashMap::new(),
            context: ScaleContext::new(),
            glyphs: HashMap::new(),
            size,
            metrics: measure(&regular, size),
        };
        fonts.set_size(size);
        Some(fonts)
    }

    /// Size in physical pixels.
    pub fn set_size(&mut self, size: f32) {
        self.size = size;
        self.glyphs.clear();
        if let Some(regular) = &self.faces[0] {
            self.metrics = measure(regular, size);
        }
    }

    pub fn glyph(&mut self, c: char, bold: bool, italic: bool) -> Option<Rc<Glyph>> {
        let key = (c, bold, italic);
        if let Some(known) = self.glyphs.get(&key) {
            return known.clone();
        }
        let glyph = self.render(c, bold, italic).map(Rc::new);
        // Enough for any real text; keeps a stream of random characters in check.
        if self.glyphs.len() >= 4096 {
            self.glyphs.clear();
        }
        self.glyphs.insert(key, glyph.clone());
        glyph
    }

    fn face_for(&mut self, c: char, bold: bool, italic: bool) -> Option<Rc<Face>> {
        let has = |face: &Rc<Face>| face.font().charmap().map(c) != 0;
        let styled = &self.faces[usize::from(bold) + 2 * usize::from(italic)];
        for face in [styled, &self.faces[0]].into_iter().flatten() {
            if has(face) {
                return Some(face.clone());
            }
        }
        self.fallbacks
            .entry(c as u32 >> 8)
            .or_insert_with(|| {
                let pattern = format!("monospace:charset={:x}", c as u32);
                Face::find(&pattern).map(Rc::new)
            })
            .clone()
            .filter(|face| has(face))
    }

    fn render(&mut self, c: char, bold: bool, italic: bool) -> Option<Glyph> {
        let face = self.face_for(c, bold, italic)?;
        let font = face.font();
        let id = font.charmap().map(c);
        let mut scaler = self.context.builder(font).size(self.size).hint(true).build();
        let image = Render::new(&[Source::Outline, Source::Bitmap(StrikeWith::BestFit)])
            .format(Format::Alpha)
            .render(&mut scaler, id)?;
        let coverage = match image.content {
            Content::Mask => image.data,
            // Coloured glyphs are drawn in the text colour.
            _ => image.data.as_chunks::<4>().0.iter().map(|p| p[3]).collect(),
        };
        Some(Glyph {
            left: image.placement.left,
            top: image.placement.top,
            width: image.placement.width as usize,
            height: image.placement.height as usize,
            coverage,
        })
    }
}

fn measure(face: &Face, size: f32) -> Metrics {
    let font = face.font();
    let metrics = font.metrics(&[]).scale(size);
    let advance = font.glyph_metrics(&[]).scale(size).advance_width(font.charmap().map('0'));
    let ascent = metrics.ascent.ceil();
    let height = (ascent + metrics.descent.abs().ceil() + metrics.leading.max(0.0)).ceil();
    Metrics {
        width: (advance.round() as usize).max(1),
        height: (height as usize).max(1),
        baseline: ascent as i32,
        line: ((size / 14.0).round() as usize).max(1),
    }
}
