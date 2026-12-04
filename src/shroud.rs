//! Шторка: окно над строкой меню со снимком полосы строки. Под ней на миг встают иконки, которые
//! Nook снимает или нажимает: их не видно, и мышь пользователя до них не доходит.

use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSImage, NSImageView, NSPanel, NSScreen, NSStatusWindowLevel,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::CGRect;
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSPoint, NSRect, NSSize};

pub struct Shroud {
    window: Retained<NSPanel>,
}

impl Shroud {
    /// Окно без рамки: окна с заголовком macOS не пускает в полосу строки меню.
    pub fn new(mtm: MainThreadMarker) -> Self {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let window = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        unsafe { window.setReleasedWhenClosed(false) };
        window.setLevel(NSStatusWindowLevel + 1);
        window.setBecomesKeyOnlyIfNeeded(true);
        window.setHidesOnDeactivate(false);
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        Self { window }
    }

    /// Показывает `image` в прямоугольнике `rect` — координаты CG, от левого верхнего угла
    /// основного экрана.
    pub fn show(&mut self, mtm: MainThreadMarker, image: &CGImage, rect: CGRect) {
        // Начало координат Cocoa — низ основного экрана (первого в списке).
        let Some(primary) = NSScreen::screens(mtm).firstObject() else { return };
        let top = primary.frame().origin.y + primary.frame().size.height;
        let size = NSSize::new(rect.size.width, rect.size.height);
        let frame = NSRect::new(NSPoint::new(rect.origin.x, top - rect.origin.y - rect.size.height), size);
        let picture = NSImage::initWithCGImage_size(NSImage::alloc(), image, size);
        let view = NSImageView::imageViewWithImage(&picture, mtm);
        view.setImageScaling(objc2_app_kit::NSImageScaling::ScaleAxesIndependently);
        self.window.setContentView(Some(&view));
        self.window.setFrame_display(frame, true);
        self.window.setIgnoresMouseEvents(false);
        self.window.orderFrontRegardless();
    }

    pub fn hide(&mut self) {
        self.window.orderOut(None);
    }

    /// Номер окна шторки: снимки экрана её исключают.
    pub fn window_id(&self) -> u32 {
        self.window.windowNumber() as u32
    }
}
