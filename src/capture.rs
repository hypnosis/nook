//! Снимки участков экрана: пустая полоса строки для шторки и иконки для панели и редактора.
//! Нужна «Запись экрана». Окна шторки из снимка исключаются, иконки под ней видны.

use std::sync::mpsc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_core_foundation::{CFRetained, CGRect};
use objc2_core_graphics::{CGImage, CGMainDisplayID};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow};

use crate::tuning::SHOT_TIMEOUT;

/// Снимок участка `rect` главного экрана без окон `hidden`.
/// Блокирует поток до готовности снимка, поэтому только из фонового потока.
pub fn screen_rect(rect: CGRect, hidden: &[u32]) -> Option<CFRetained<CGImage>> {
    let hidden = hidden.to_vec();
    let (sender, receiver) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit отдаёт живой объект или null; retain берёт свою ссылку.
        let Some(content) = (unsafe { Retained::retain(content) }) else {
            log_error("SCShareableContent", error);
            let _ = sender.send(None);
            return;
        };
        let displays = unsafe { content.displays() };
        let Some(display) = displays.iter().find(|d| unsafe { d.displayID() } == CGMainDisplayID()) else {
            let _ = sender.send(None);
            return;
        };
        let excluded: Vec<Retained<SCWindow>> = unsafe { content.windows() }
            .iter()
            .filter(|window| hidden.contains(&unsafe { window.windowID() }))
            .collect();
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::from_retained_slice(&excluded),
            )
        };
        let scale = unsafe { filter.pointPixelScale() } as f64;
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setSourceRect(rect);
            config.setWidth((rect.size.width * scale).round() as usize);
            config.setHeight((rect.size.height * scale).round() as usize);
            config.setShowsCursor(false);
        }
        let sender = sender.clone();
        let done = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit отдаёт снимок, живой на время обработчика, или null; retain берёт свою ссылку.
            let image = std::ptr::NonNull::new(image).map(|image| unsafe { CFRetained::retain(image) });
            if image.is_none() {
                log_error("снимок участка", error);
            }
            let _ = sender.send(image);
        });
        unsafe {
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(&filter, &config, Some(&done));
        }
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, true, &handler,
        );
    }
    receiver.recv_timeout(SHOT_TIMEOUT).ok().flatten()
}


fn log_error(what: &str, error: *mut NSError) {
    // SAFETY: ScreenCaptureKit отдаёт живую ошибку или null.
    let text = unsafe { error.as_ref() }
        .map(|e| e.localizedDescription().to_string())
        .unwrap_or_else(|| "без описания".into());
    log::warn!("{what}: ошибка {text}");
}
