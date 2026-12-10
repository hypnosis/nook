//! Снимок иконки из строки → картинка без фона. Одноцветная иконка становится маской-шаблоном,
//! цвет ей даёт macOS по теме: в светлой чёрная, в тёмной белая. Цветная остаётся в цвете,
//! она одинакова в обеих темах.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_app_kit::NSImage;
use objc2_core_foundation::{CFRetained, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo,
};
use objc2_foundation::NSSize;

/// Наименьший контраст иконки с фоном: слабее — шум фона, а не иконка.
const MIN_CONTRAST: f64 = 60.0;
/// Доля контраста иконки, ниже которой отличие от фона — край плашки или шум, а не иконка.
const NOISE_SHARE: f64 = 0.2;
/// Доля ячейки, с которой цвет — фон (строка или плашка), а не иконка.
const BACKGROUND_SHARE: f64 = 0.05;
/// Наибольшее отличие плашки от строки в долях контраста иконки: дальше — уже иконка.
const PLATE_SHARE: f64 = 0.4;
/// Сколько младших битов канала отбросить, сводя близкие цвета в один при поиске фона.
const BIN_SHIFT: u8 = 3;
/// Пиксель с такой непрозрачностью считается частью иконки.
const SOLID_ALPHA: u8 = 128;
/// Доля сплошных пикселей в крайнем ряду, с которой снимок — брак: иконка уже сдвигается
/// или под ней подсветка, а не сама иконка.
const EDGE_STRIPE: f64 = 0.5;
/// Разница самого яркого и самого тусклого канала, с которой пиксель цветной.
const COLOR_CHROMA: u8 = 60;
/// Доля цветных пикселей среди сплошных, с которой иконка цветная.
const COLOR_SHARE: f64 = 0.15;

/// Иконка без фона строки и отпечаток её пикселей: одинаковый отпечаток — та же картинка.
/// Брак — пустой снимок или полоса по верхнему или нижнему краю: тогда `None`, прежняя
/// картинка остаётся.
pub fn icon(image: &CGImage, size: NSSize) -> Option<(Retained<NSImage>, u64)> {
    let mut pixels = Pixels::from_cg(image)?;
    pixels.remove_background()?;
    if pixels.is_empty() || pixels.has_edge_stripe() {
        return None;
    }
    let template = !pixels.is_colored();
    if template {
        pixels.drop_color();
    }
    let print = pixels.print();
    let image = pixels.render(size)?;
    image.setTemplate(template);
    Some((image, print))
}

/// Пиксели снимка в RGBA с умноженной альфой.
struct Pixels {
    data: Vec<u8>,
    width: usize,
    height: usize,
}

impl Pixels {
    fn from_cg(cg: &CGImage) -> Option<Self> {
        let (width, height) = (CGImage::width(Some(cg)), CGImage::height(Some(cg)));
        let mut pixels = Self { data: vec![0; width * height * 4], width, height };
        let context = pixels.context()?;
        let rect = CGRect::new(Default::default(), CGSize::new(width as f64, height as f64));
        CGContext::draw_image(Some(&context), rect, Some(cg));
        Some(pixels)
    }

    fn context(&mut self) -> Option<CFRetained<CGContext>> {
        let space = CGColorSpace::new_device_rgb()?;
        unsafe {
            CGBitmapContextCreate(
                self.data.as_mut_ptr() as *mut c_void,
                self.width,
                self.height,
                8,
                self.width * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
    }

    /// Вычитает фон: прозрачность — отличие пикселя от фона в долях полного контраста иконки,
    /// так края сглаживания остаются полупрозрачными, как в строке. Цвет — без фона.
    fn remove_background(&mut self) -> Option<()> {
        if self.height < 3 || self.width < 3 {
            return None;
        }
        // Фон — цвета, которыми залиты заметные части ячейки: строка и плашка подсветки под
        // иконкой. Каждый пиксель сравнивается с ближайшим из них.
        let mut bins: std::collections::HashMap<[u8; 3], (usize, [f64; 3])> = std::collections::HashMap::new();
        for pixel in self.data.chunks_exact(4) {
            let entry = bins.entry([pixel[0] >> BIN_SHIFT, pixel[1] >> BIN_SHIFT, pixel[2] >> BIN_SHIFT]).or_default();
            entry.0 += 1;
            entry.1.iter_mut().zip(&pixel[..3]).for_each(|(sum, value)| *sum += f64::from(*value));
        }
        let total = (self.width * self.height) as f64;
        let mean = |(count, sums): &(usize, [f64; 3])| sums.map(|sum| sum / *count as f64);
        let distance = |back: &[f64; 3], pixel: &[f64; 3]| {
            back.iter().zip(pixel).map(|(back, value)| (value - back).abs()).fold(0.0, f64::max)
        };
        let primary = mean(bins.values().max_by_key(|(count, _)| *count)?);
        let pixel_of = |pixel: &[u8]| [f64::from(pixel[0]), f64::from(pixel[1]), f64::from(pixel[2])];
        let full = self.data.chunks_exact(4).map(|pixel| distance(&primary, &pixel_of(pixel))).fold(MIN_CONTRAST, f64::max);
        // Плашка — большой участок, близкий к строке; иконка от строки далеко, даже сплошная.
        let backgrounds: Vec<[f64; 3]> = bins
            .values()
            .filter(|(count, _)| *count as f64 >= total * BACKGROUND_SHARE)
            .map(mean)
            .filter(|back| distance(&primary, back) < full * PLATE_SHARE)
            .chain([primary])
            .collect();
        let nearest = |pixel: &[u8]| {
            let pixel = pixel_of(pixel);
            backgrounds
                .iter()
                .map(|back| (distance(back, &pixel), *back))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap_or((0.0, primary))
        };
        let contrast = self.data.chunks_exact(4).map(|pixel| nearest(pixel).0).fold(MIN_CONTRAST, f64::max);
        for pixel in self.data.chunks_exact_mut(4) {
            let (difference, background) = nearest(pixel);
            // Слабое отличие — край плашки или шум строки, а не иконка.
            let share = (difference / contrast).min(1.0);
            let alpha = if share < NOISE_SHARE { 0.0 } else { share };
            for (channel, back) in pixel[..3].iter_mut().zip(background) {
                *channel = (f64::from(*channel) - back * (1.0 - alpha)).clamp(0.0, 255.0 * alpha) as u8;
            }
            pixel[3] = (alpha * 255.0) as u8;
        }
        Some(())
    }

    /// Заметная доля сплошных пикселей заметно цветная.
    fn is_colored(&self) -> bool {
        let solid = self.data.chunks_exact(4).filter(|pixel| pixel[3] >= SOLID_ALPHA);
        let (mut colored, mut total) = (0usize, 0usize);
        for pixel in solid {
            let unmultiply = |value: u8| (u32::from(value) * 255 / u32::from(pixel[3])).min(255);
            let channels = pixel[..3].iter().map(|&value| unmultiply(value));
            let (high, low) = channels.fold((0, 255), |(high, low), value| (high.max(value), low.min(value)));
            colored += usize::from(high - low >= u32::from(COLOR_CHROMA));
            total += 1;
        }
        total > 0 && colored as f64 >= total as f64 * COLOR_SHARE
    }

    /// Только прозрачность: цвет маске даёт macOS.
    fn drop_color(&mut self) {
        for pixel in self.data.chunks_exact_mut(4) {
            pixel[..3].fill(0);
        }
    }

    fn solid_in_row(&self, y: usize) -> usize {
        let row = &self.data[y * self.width * 4..(y + 1) * self.width * 4];
        row.chunks_exact(4).filter(|pixel| pixel[3] >= SOLID_ALPHA).count()
    }

    fn is_empty(&self) -> bool {
        (0..self.height).all(|y| self.solid_in_row(y) == 0)
    }

    fn has_edge_stripe(&self) -> bool {
        let limit = (self.width as f64 * EDGE_STRIPE) as usize;
        [0, self.height - 1].iter().any(|&y| self.solid_in_row(y) > limit)
    }

    fn print(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (self.width, self.height, &self.data).hash(&mut hasher);
        hasher.finish()
    }

    fn render(&mut self, size: NSSize) -> Option<Retained<NSImage>> {
        let context = self.context()?;
        let cg = CGBitmapContextCreateImage(Some(&context))?;
        Some(NSImage::initWithCGImage_size(NSImage::alloc(), &cg, size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Светлая полоса строки с иконкой цвета `color` в середине; `stripe` — сплошной нижний ряд.
    fn bar_with(stripe: bool, color: [u8; 3]) -> Pixels {
        let (width, height) = (20, 12);
        let mut data = vec![230u8; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let icon = (4..8).contains(&y) && (6..14).contains(&x);
                let line = stripe && y == height - 1;
                if icon {
                    data[(y * width + x) * 4..][..3].copy_from_slice(&color);
                }
                if line {
                    data[(y * width + x) * 4..][..3].copy_from_slice(&[20, 20, 20]);
                }
            }
        }
        Pixels { data, width, height }
    }

    fn bar(stripe: bool) -> Pixels {
        bar_with(stripe, [20, 20, 20])
    }

    #[test]
    fn dark_icon_is_monochrome() {
        let mut pixels = bar(false);
        pixels.remove_background().unwrap();
        assert!(!pixels.is_colored());
    }

    #[test]
    fn red_icon_keeps_color() {
        let mut pixels = bar_with(false, [220, 30, 30]);
        pixels.remove_background().unwrap();
        assert!(pixels.is_colored());
    }

    #[test]
    fn icon_becomes_mask() {
        let mut pixels = bar(false);
        pixels.remove_background().unwrap();
        assert!(!pixels.is_empty());
        assert!(!pixels.has_edge_stripe());
        assert_eq!(pixels.solid_in_row(5), 8);
        assert_eq!(pixels.solid_in_row(0), 0);
    }

    #[test]
    fn edge_keeps_partial_alpha() {
        let mut pixels = bar(false);
        // Край сглаживания: пиксель на полпути между фоном и иконкой.
        pixels.data[(5 * 20 + 5) * 4..][..3].copy_from_slice(&[125, 125, 125]);
        pixels.remove_background().unwrap();
        let alpha = pixels.data[(5 * 20 + 5) * 4 + 3];
        assert!((110..=145).contains(&alpha), "alpha {alpha}");
    }

    #[test]
    fn stripe_at_edge_is_rejected() {
        let mut pixels = bar(true);
        pixels.remove_background().unwrap();
        assert!(pixels.has_edge_stripe());
    }

    /// Плашка подсветки под иконкой: темнее строки, не доходит до верхних и нижних рядов.
    #[test]
    fn plate_under_icon_is_background() {
        let mut pixels = bar(false);
        for y in 2..10 {
            for x in 1..19 {
                let pixel = &mut pixels.data[(y * 20 + x) * 4..][..3];
                if pixel[0] == 230 {
                    pixel.copy_from_slice(&[200, 200, 200]);
                }
            }
        }
        pixels.remove_background().unwrap();
        assert_eq!(pixels.solid_in_row(5), 8, "только иконка");
        assert_eq!(pixels.solid_in_row(3), 0, "плашка — фон");
        assert!((0..20 * 12).all(|i| i / 20 == 5 || i / 20 == 4 || i / 20 == 6 || i / 20 == 7 || pixels.data[i * 4 + 3] == 0), "края плашки не остаются");
    }

    #[test]
    fn plain_bar_is_empty() {
        let mut pixels = Pixels { data: vec![230; 20 * 12 * 4], width: 20, height: 12 };
        pixels.remove_background().unwrap();
        assert!(pixels.is_empty());
    }
}
