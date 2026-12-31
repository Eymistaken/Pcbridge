//! Pictures in memory: PNG in and out, cutting, scaling, brightening, and many
//! of them on one sheet.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::imageops::{self, FilterType as Scale};
use image::{GrayImage, ImageEncoder, ImageFormat, ImageReader, Limits, Rgb, RgbImage};

/// What the PNG says about its size, when it is one.
#[must_use]
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    let is_png = data.len() >= 24 && data.starts_with(b"\x89PNG\r\n\x1a\n");
    if !is_png || &data[12..16] != b"IHDR" {
        return None;
    }
    let number =
        |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    Some((number(16), number(20)))
}

pub fn read(png: &[u8]) -> Result<RgbImage, String> {
    let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    // A 16K monitor is 400 MB; more is no picture of a screen.
    let mut limits = Limits::default();
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    reader
        .decode()
        .map(|image| image.to_rgb8())
        .map_err(|error| error.to_string())
}

fn encoded(data: &[u8], size: (u32, u32), color: image::ExtendedColorType) -> Vec<u8> {
    let mut out = Vec::new();
    // `Best` takes twelve times as long for 5 % (measured with a real screen).
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
    encoder
        .write_image(data, size.0, size.1, color)
        .expect("a picture in memory can be written into memory");
    out
}

#[must_use]
pub fn png(image: &RgbImage) -> Vec<u8> {
    encoded(
        image.as_raw(),
        image.dimensions(),
        image::ExtendedColorType::Rgb8,
    )
}

#[must_use]
pub fn gray_png(image: &GrayImage) -> Vec<u8> {
    encoded(
        image.as_raw(),
        image.dimensions(),
        image::ExtendedColorType::L8,
    )
}

/// Left, top, width, height.
#[must_use]
pub fn cut(image: &RgbImage, area: [u32; 4]) -> RgbImage {
    imageops::crop_imm(image, area[0], area[1], area[2], area[3]).to_image()
}

#[must_use]
pub fn scale(image: &RgbImage, size: (u32, u32)) -> RgbImage {
    if size == image.dimensions() {
        return image.clone();
    }
    imageops::resize(image, size.0, size.1, Scale::Lanczos3)
}

/// The size within these limits, never a larger one. 0 is no limit; a long edge
/// of 0 is the full resolution whatever the pixels.
#[must_use]
pub fn fitting(size: (u32, u32), long_edge: u32, max_pixels: u64) -> (u32, u32) {
    if long_edge == 0 {
        return size;
    }
    let (width, height) = (f64::from(size.0), f64::from(size.1));
    let mut ratio = (f64::from(long_edge) / width.max(height)).min(1.0);
    if max_pixels > 0 && width * height * ratio * ratio > max_pixels as f64 {
        ratio = (max_pixels as f64 / (width * height)).sqrt();
    }
    if ratio >= 1.0 {
        return size;
    }
    let side = |length: f64| (length * ratio).round_ties_even().max(1.0) as u32;
    (side(width), side(height))
}

/// How bright a dark picture becomes.
const TARGET: f64 = 0.45;
const DARK: f64 = 0.35;
const MIN_GAMMA: f64 = 0.35;
/// What is cut off at each end.
const CUTOFF: f64 = 0.005;

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Brightened {
    pub low: usize,
    pub high: usize,
    pub gamma: f64,
    pub mean_before: f64,
    pub mean_after: f64,
}

/// Where this share of the pixels is passed.
fn percentile(histogram: &[u64; 256], share: f64) -> usize {
    let wanted = histogram.iter().sum::<u64>() as f64 * share;
    let mut run = 0;
    let passed = histogram.iter().position(|count| {
        run += count;
        run as f64 > wanted
    });
    passed.unwrap_or(255)
}

/// Makes a dark or pale picture readable. Only the brightness is changed: the
/// same curve on red, green and blue turned a dark background blue.
#[must_use]
pub fn brighten(image: &RgbImage) -> (RgbImage, Brightened) {
    let luma = |pixel: &Rgb<u8>| {
        let [r, g, b] = pixel.0.map(f64::from);
        0.299 * r + 0.587 * g + 0.114 * b
    };
    let mut histogram = [0_u64; 256];
    for pixel in image.pixels() {
        histogram[luma(pixel).round() as usize] += 1;
    }
    let total = histogram.iter().sum::<u64>().max(1) as f64;
    let mean = |value: &dyn Fn(usize) -> f64| {
        let sum: f64 = histogram
            .iter()
            .enumerate()
            .map(|(v, n)| value(v) * *n as f64)
            .sum();
        sum / total
    };
    let (mut low, mut high) = (
        percentile(&histogram, CUTOFF),
        percentile(&histogram, 1.0 - CUTOFF),
    );
    if high.saturating_sub(low) < 16 {
        // Nearly flat: noise made 16 times stronger says nothing.
        high = (low + 16).min(255);
        low = high - 16;
    }
    let stretched = |v: usize| ((v as f64 - low as f64) / (high - low) as f64).clamp(0.0, 1.0);
    let middle = mean(&stretched);
    let gamma = if middle > 0.0 && middle < DARK {
        (TARGET.ln() / middle.ln()).max(MIN_GAMMA)
    } else {
        1.0
    };
    let curve: Vec<f64> = (0..256)
        .map(|v| (255.0 * stretched(v).powf(gamma)).round())
        .collect();
    let mut out = image.clone();
    for pixel in out.pixels_mut() {
        let y = luma(pixel);
        let change = curve[y.round() as usize] - y;
        pixel.0 = pixel
            .0
            .map(|part| (f64::from(part) + change).round().clamp(0.0, 255.0) as u8);
    }
    let short = |value: f64| (value * 1000.0).round() / 1000.0;
    let done = Brightened {
        low,
        high,
        gamma: short(gamma),
        mean_before: short(mean(&|v| v as f64) / 255.0),
        mean_after: short(mean(&|v| curve[v]) / 255.0),
    };
    (out, done)
}

/// The signs of a label, five pixels wide and seven high, a byte for a row.
const SIGNS: [(char, [u8; 7]); 14] = [
    ('0', [14, 17, 19, 21, 25, 17, 14]),
    ('1', [4, 12, 4, 4, 4, 4, 14]),
    ('2', [14, 17, 1, 2, 4, 8, 31]),
    ('3', [31, 2, 4, 2, 1, 17, 14]),
    ('4', [2, 6, 10, 18, 31, 2, 2]),
    ('5', [31, 16, 30, 1, 1, 17, 14]),
    ('6', [6, 8, 16, 30, 17, 17, 14]),
    ('7', [31, 1, 2, 4, 8, 8, 8]),
    ('8', [14, 17, 17, 14, 17, 17, 14]),
    ('9', [14, 17, 17, 15, 1, 2, 12]),
    ('.', [0, 0, 0, 0, 0, 12, 12]),
    ('-', [0, 0, 0, 31, 0, 0, 0]),
    ('#', [10, 10, 31, 10, 31, 10, 10]),
    ('s', [0, 0, 14, 16, 14, 1, 30]),
];

/// Writes digits, `.`, `-`, `#` and `s` in white, twice as large as they are
/// above. Anything else leaves a gap.
pub fn write(image: &mut RgbImage, mut x: u32, y: u32, text: &str) {
    for sign in text.chars() {
        let rows = SIGNS
            .iter()
            .find(|(known, _)| *known == sign)
            .map(|(_, rows)| rows);
        for (row, bits) in rows.into_iter().flatten().enumerate() {
            for column in (0..5).filter(|column| bits >> (4 - column) & 1 == 1) {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let at = (x + column * 2 + dx, y + row as u32 * 2 + dy);
                    if let Some(pixel) = image.get_pixel_mut_checked(at.0, at.1) {
                        *pixel = Rgb([255; 3]);
                    }
                }
            }
        }
        x += 12;
    }
}
