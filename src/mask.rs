//! Снимок иконки из строки → одноцветная маска-шаблон. Цвет маске даёт macOS по теме:
//! в светлой иконка чёрная, в тёмной белая, как в самой строке.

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

/// Отличие канала от фона строки, с которого пиксель иконки становится непрозрачным.
const BACKGROUND_SPREAD: f64 = 90.0;
/// Пиксель с такой непрозрачностью считается частью иконки.
const SOLID_ALPHA: u8 = 128;
/// Доля сплошных пикселей в крайнем ряду, с которой снимок — брак: иконка уже сдвигается
/// или под ней подсветка, а не сама иконка.
const EDGE_STRIPE: f64 = 0.5;

/// Маска иконки без фона строки. Брак — пустой снимок или полоса по верхнему или нижнему
/// краю: тогда `None`, прежняя картинка остаётся.
pub fn mask(image: &CGImage, size: NSSize) -> Option<Retained<NSImage>> {
    let mut pixels = Pixels::from_cg(image)?;
    pixels.remove_background()?;
    if pixels.is_empty() || pixels.has_edge_stripe() {
        return None;
    }
    let image = pixels.render(size)?;
    image.setTemplate(true);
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

    /// Оставляет только прозрачность по самому сильному отличию канала от фона; цвет — чёрный.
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
        for pixel in self.data.chunks_exact_mut(4) {
            let difference = background
                .iter()
                .zip(pixel.iter())
                .map(|(back, value)| (f64::from(*value) - back).abs())
                .fold(0.0, f64::max);
            pixel.copy_from_slice(&[0, 0, 0, ((difference / BACKGROUND_SPREAD).min(1.0) * 255.0) as u8]);
        }
        Some(())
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

    /// Светлая полоса строки с тёмной иконкой в середине; `stripe` — сплошной нижний ряд.
    fn bar(stripe: bool) -> Pixels {
        let (width, height) = (20, 12);
        let mut data = vec![230u8; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let icon = (4..8).contains(&y) && (6..14).contains(&x);
                let line = stripe && y == height - 1;
                if icon || line {
                    data[(y * width + x) * 4..][..3].copy_from_slice(&[20, 20, 20]);
                }
            }
        }
        Pixels { data, width, height }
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
