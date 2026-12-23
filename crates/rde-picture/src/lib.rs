//! Decodes pictures from files that may be broken or huge.

pub use image::RgbaImage;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use std::path::Path;

/// What a program is willing to spend on one picture.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub file: u64,
    pub side: u32,
    pub memory: u64,
}

impl Budget {
    /// For many small previews.
    pub const PREVIEW: Self = Self { file: 40 << 20, side: 12_000, memory: 96 << 20 };
    /// For one picture somebody wants to see.
    pub const VIEW: Self = Self { file: 200 << 20, side: 30_000, memory: 400 << 20 };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    /// Cannot be opened.
    Missing,
    TooLarge,
    /// Broken, or a format we do not know.
    Unreadable,
}

/// The picture the right way up.
pub fn load(path: &Path, budget: Budget) -> Result<DynamicImage, Problem> {
    decode(path, budget, None)
}

/// At most `side` pixels wide and high.
pub fn preview(path: &Path, side: u32) -> Result<RgbaImage, Problem> {
    Ok(decode(path, Budget::PREVIEW, Some(side))?.into_rgba8())
}

fn decode(path: &Path, budget: Budget, side: Option<u32>) -> Result<DynamicImage, Problem> {
    let meta = path.metadata().map_err(|_| Problem::Missing)?;
    if !meta.is_file() {
        return Err(Problem::Missing);
    }
    if meta.len() > budget.file {
        return Err(Problem::TooLarge);
    }
    let reader = ImageReader::open(path).map_err(|_| Problem::Missing)?;
    let mut reader = reader.with_guessed_format().map_err(|_| Problem::Missing)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(budget.side);
    limits.max_image_height = Some(budget.side);
    limits.max_alloc = Some(budget.memory);
    reader.limits(limits);
    let problem = |error| match error {
        image::ImageError::Limits(_) => Problem::TooLarge,
        _ => Problem::Unreadable,
    };
    let mut decoder = reader.into_decoder().map_err(problem)?;
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).map_err(problem)?;
    if let Some(side) = side.filter(|side| image.width() > *side || image.height() > *side) {
        image = image.thumbnail(side, side);
    }
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Ok(image)
}

/// Fills `width` by `height` completely, cutting off what is too much. The result is in
/// the byte order `B G R x` that screens use.
pub fn fill(path: &Path, width: u32, height: u32) -> Result<Vec<u8>, Problem> {
    let image = load(path, Budget::VIEW)?.into_rgb8();
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 || width == 0 || height == 0 {
        return Err(Problem::Unreadable);
    }
    let (x, y, w, h) = middle((w, h), (width, height));
    let scaled = if (w, h) == (width, height) {
        imageops::crop_imm(&image, x, y, w, h).to_image()
    } else {
        let part = imageops::crop_imm(&image, x, y, w, h);
        imageops::resize(&*part, width, height, FilterType::Triangle)
    };
    drop(image);
    Ok(scaled.pixels().flat_map(|p| [p.0[2], p.0[1], p.0[0], 0xff]).collect())
}

/// The largest part from the middle of a picture with the proportions of the screen.
fn middle((w, h): (u32, u32), (width, height): (u32, u32)) -> (u32, u32, u32, u32) {
    let (wide, high) = (u64::from(width), u64::from(height));
    let fit_width = ((u64::from(h) * wide / high) as u32).clamp(1, w);
    let fit_height = ((u64::from(w) * high / wide) as u32).clamp(1, h);
    let (part_w, part_h) = if fit_width < w { (fit_width, h) } else { (w, fit_height) };
    ((w - part_w) / 2, (h - part_h) / 2, part_w, part_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_the_middle() {
        assert_eq!(middle((1920, 1200), (1920, 1080)), (0, 60, 1920, 1080));
        assert_eq!(middle((1920, 1200), (1024, 768)), (160, 0, 1600, 1200));
        assert_eq!(middle((10, 10), (10, 10)), (0, 0, 10, 10));
        assert_eq!(middle((1, 1000), (1000, 1)), (0, 499, 1, 1));
    }

    #[test]
    fn sizes_and_garbage() {
        let dir = std::env::temp_dir().join(format!("rde-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("a.png"), dir.join("b.png"));
        image::RgbImage::from_pixel(400, 200, image::Rgb([1, 2, 3])).save(&good).unwrap();
        std::fs::write(&bad, "not a picture").unwrap();
        assert_eq!(preview(&good, 128).unwrap().dimensions(), (128, 64));
        assert_eq!(preview(&bad, 128), Err(Problem::Unreadable));
        assert_eq!(preview(&dir, 128), Err(Problem::Missing));
        let bytes = fill(&good, 30, 20).unwrap();
        assert_eq!((bytes.len(), &bytes[..4]), (2400, &[3, 2, 1, 255][..]));
        let small = Budget { file: 10, ..Budget::VIEW };
        assert_eq!(load(&good, small).err(), Some(Problem::TooLarge));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
