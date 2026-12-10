//! Кэш картинок значков на диске: чтобы панель после перезапуска Nook сразу была с картинками.
//! Правда — реестр в памяти; диск пишется при закрытии панели, если картинки менялись, и при
//! выходе, читается один раз на старте.

use std::fs;
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_app_kit::NSImage;
use objc2_foundation::{NSData, NSSize};

/// Картинка из кэша: приложение, номер значка, картинка, ширина и отпечаток.
pub struct Cached {
    pub app: String,
    pub index: usize,
    pub picture: Retained<NSImage>,
    pub width: f64,
    pub print: u64,
}

fn dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Caches/com.hypnosis.nook/icons"))
}

/// Имя файла: `app#номер#ширина x высота#отпечаток#t|c.tiff`; `t` — маска-шаблон.
fn file_name(app: &str, index: usize, size: NSSize, print: u64, template: bool) -> String {
    let kind = if template { "t" } else { "c" };
    format!("{app}#{index}#{}x{}#{print:016x}#{kind}.tiff", size.width, size.height)
}

fn parse(name: &str) -> Option<(String, usize, NSSize, u64, bool)> {
    let stem = name.strip_suffix(".tiff")?;
    let mut parts = stem.rsplitn(5, '#');
    let template = parts.next()? == "t";
    let print = u64::from_str_radix(parts.next()?, 16).ok()?;
    let (width, height) = parts.next()?.split_once('x')?;
    let size = NSSize::new(width.parse().ok()?, height.parse().ok()?);
    let index = parts.next()?.parse().ok()?;
    let app = parts.next()?.to_string();
    Some((app, index, size, print, template))
}

/// Заменяет кэш на диске картинками `shots`: приложение, номер, картинка, отпечаток.
pub fn save<'a>(shots: impl Iterator<Item = (&'a str, usize, &'a NSImage, u64)>) {
    let Some(dir) = dir() else { return };
    let _ = fs::remove_dir_all(&dir);
    if let Err(error) = fs::create_dir_all(&dir) {
        log::warn!("кэш значков: папка не создалась — {error}");
        return;
    }
    let mut saved = 0;
    for (app, index, picture, print) in shots {
        let Some(data) = picture.TIFFRepresentation() else { continue };
        let name = file_name(app, index, picture.size(), print, picture.isTemplate());
        if fs::write(dir.join(name), data.to_vec()).is_ok() {
            saved += 1;
        }
    }
    log::debug!("кэш значков: записано {saved}");
}

/// Картинки из кэша на диске; файл, который не читается, пропускается.
pub fn load() -> Vec<Cached> {
    let Some(entries) = dir().and_then(|dir| fs::read_dir(dir).ok()) else { return Vec::new() };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let (app, index, size, print, template) = parse(entry.file_name().to_str()?)?;
            let bytes = fs::read(entry.path()).ok()?;
            let picture = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&bytes))?;
            picture.setSize(size);
            picture.setTemplate(template);
            Some(Cached { app, index, picture, width: size.width, print })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_round_trips() {
        let name = file_name("com.google.drivefs", 1, NSSize::new(32.0, 24.0), 0xabc, true);
        let (app, index, size, print, template) = parse(&name).unwrap();
        assert_eq!((app.as_str(), index, size.width, size.height, print, template), ("com.google.drivefs", 1, 32.0, 24.0, 0xabc, true));
    }
}
