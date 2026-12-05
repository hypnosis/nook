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
/// Пиксель с такой непрозрачностью считается частью иконки.
const SOLID_ALPHA: u8 = 128;
/// Доля сплошных пикселей в крайнем ряду, с которой снимок — брак: иконка уже сдвигается
/// или под ней подсветка, а не сама иконка.
const EDGE_STRIPE: f64 = 0.5;
/// Разница самого яркого и самого тусклого канала, с которой пиксель цветной.
const COLOR_CHROMA: u8 = 60;
/// Доля цветных пикселей среди сплошных, с которой иконка цветная.
const COLOR_SHARE: f64 = 0.15;

/// Иконка без фона строки. Брак — пустой снимок или полоса по верхнему или нижнему краю:
/// тогда `None`, прежняя картинка остаётся.
pub fn icon(image: &CGImage, size: NSSize) -> Option<Retained<NSImage>> {
    let mut pixels = Pixels::from_cg(image)?;
    pixels.remove_background()?;
    if pixels.is_empty() || pixels.has_edge_stripe() {
        return None;
    }
    let template = !pixels.is_colored();
    if template {
        pixels.drop_color();
    }
    let image = pixels.render(size)?;
    image.setTemplate(template);
    Some(image)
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
        // Фон — верхний ряд и крайние столбцы: под нижним краем строки может быть чужое окно.
        let (width, height) = (self.width, self.height);
        let column = move |x: usize| (0..height).map(move |y| (y * width + x) * 4);
        let starts = (0..width).map(|x| x * 4).chain(column(0)).chain(column(width - 1));
        let mut background = [0.0f64; 3];
        let mut count = 0.0;
        for start in starts {
            for (sum, value) in background.iter_mut().zip(&self.data[start..start + 3]) {
                *sum += f64::from(*value);
            }
            count += 1.0;
        }
        background.iter_mut().for_each(|sum| *sum /= count);
        let difference = |pixel: &[u8]| {
            background.iter().zip(pixel).map(|(back, value)| (f64::from(*value) - back).abs()).fold(0.0, f64::max)
        };
        let contrast = self.data.chunks_exact(4).map(difference).fold(MIN_CONTRAST, f64::max);
        for pixel in self.data.chunks_exact_mut(4) {
            let alpha = (difference(pixel) / contrast).min(1.0);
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

    #[test]
    fn plain_bar_is_empty() {
        let mut pixels = Pixels { data: vec![230; 20 * 12 * 4], width: 20, height: 12 };
        pixels.remove_background().unwrap();
        assert!(pixels.is_empty());
    }
}
