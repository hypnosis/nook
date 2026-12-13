//! Панель под строкой меню: показывается, пока иконки раскрыты.
//!
//! Рисует иконки, которые модель раскладки отвела панели, в её порядке. Картинки — маски,
//! цвет под тему даёт macOS. Без картинок панель не показывается.

use std::collections::HashMap;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, ClassType, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSControl, NSEvent, NSImage, NSPanel, NSResponder,
    NSStatusWindowLevel, NSView, NSWindow, NSWindowButton, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSArray, NSNumber, NSPoint, NSRect, NSSize};

// HARDCODE: размеры панели; вынести в конфиг позже.
const PANEL_WIDTH: f64 = 240.0;
const PANEL_HEIGHT: f64 = 32.0;
const PANEL_GAP: f64 = 4.0;
const ICON_SPACING: f64 = 4.0;
const PANEL_PADDING: f64 = 8.0;

define_class!(
    /// Кнопка копии: левое и правое нажатие в любом месте её прямоугольника сразу зовут одно
    /// действие. Какая кнопка нажата, действие узнаёт из текущего события.
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    struct CloneButton;

    unsafe impl NSObjectProtocol for CloneButton {}

    impl CloneButton {
        /// Щелчок в прозрачную дырку картинки тоже достаётся кнопке: без рамки AppKit ловит
        /// только закрашенное.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            let frame = self.frame();
            let inside = point.x >= frame.origin.x
                && point.y >= frame.origin.y
                && point.x <= frame.origin.x + frame.size.width
                && point.y <= frame.origin.y + frame.size.height;
            (inside && !self.isHidden()).then(|| Retained::into_super(Retained::into_super(Retained::into_super(self.retain()))))
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.press();
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            self.press();
        }
    }
);

impl CloneButton {
    fn press(&self) {
        unsafe { self.sendAction_to(self.action(), self.target().as_deref()) };
    }
}

pub struct Panel {
    window: Retained<NSPanel>,
    pictures: HashMap<u32, Retained<NSImage>>,
    /// Иконки панели слева направо — вид модели раскладки.
    order: Vec<u32>,
    /// Куда поставить панель, когда придут снимки: правый край и низ.
    pending: Option<(f64, f64)>,
}

impl Panel {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(PANEL_WIDTH, PANEL_HEIGHT));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::FullSizeContentView
            | NSWindowStyleMask::NonactivatingPanel;
        let window: Retained<NSPanel> = unsafe {
            msg_send![
                NSPanel::alloc(mtm),
                initWithContentRect: rect,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setLevel(NSStatusWindowLevel);
        window.setBecomesKeyOnlyIfNeeded(true);
        window.setTitlebarAppearsTransparent(true);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        for button in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = window.standardWindowButton(button) {
                button.setHidden(true);
            }
        }
        window.setMovable(false);
        window.setHasShadow(true);
        Self {
            window,
            pictures: HashMap::new(),
            order: Vec::new(),
            pending: None,
        }
    }

    /// Показывает панель под строкой меню, правым краем у окна якоря. Если картинок
    /// ещё нет, панель появится, когда они придут.
    pub fn show_below(&mut self, anchor_window: &NSWindow) {
        let Some(screen) = anchor_window.screen() else { return };
        let right = anchor_window.frame().origin.x + anchor_window.frame().size.width;
        let top = screen.visibleFrame().origin.y + screen.visibleFrame().size.height;
        let bottom = top - PANEL_HEIGHT - PANEL_GAP;
        self.pending = Some((right, bottom));
        self.place_if_ready();
    }

    fn place_if_ready(&mut self) {
        if !self.has_icons() {
            if self.window.isVisible() {
                let frame = self.window.frame();
                self.pending = Some((frame.origin.x + frame.size.width, frame.origin.y));
                self.window.orderOut(None);
            }
            return;
        }
        let Some((right, bottom)) = self.pending.take() else { return };
        let frame = self.window.frame();
        let origin = NSPoint::new(right - frame.size.width, bottom);
        if self.window.isVisible() && frame.origin == origin {
            return;
        }
        self.window.setFrameOrigin(origin);
        self.window.orderFrontRegardless();
    }

    /// Иконки панели слева направо. Картинки других иконок больше не нужны.
    pub fn set_order(&mut self, mtm: MainThreadMarker, target: &AnyObject, order: &[u32]) {
        if self.order == order {
            return;
        }
        self.order = order.to_vec();
        self.pictures.retain(|id, _| order.contains(id));
        self.render(mtm, target);
        self.place_if_ready();
    }

    /// Свежие картинки иконок; те же, что в прошлый раз, ничего не меняют.
    pub fn set_icons(
        &mut self,
        mtm: MainThreadMarker,
        target: &AnyObject,
        images: &NSArray<NSImage>,
        ids: &NSArray<NSNumber>,
    ) {
        let mut changed = false;
        for (id, image) in ids.iter().map(|id| id.unsignedIntValue()).zip(images.iter()) {
            let same = self.pictures.get(&id).is_some_and(|known| std::ptr::eq(Retained::as_ptr(known), Retained::as_ptr(&image)));
            if !self.order.contains(&id) || same {
                continue;
            }
            changed = true;
            self.pictures.insert(id, image);
        }
        if changed {
            self.render(mtm, target);
        }
        self.place_if_ready();
    }

    fn has_icons(&self) -> bool {
        self.order.iter().any(|id| self.pictures.contains_key(id))
    }

    /// Картинки иконок панели по порядку; иконка без картинки пока не показывается.
    fn visible(&self) -> Vec<(u32, &Retained<NSImage>)> {
        self.order.iter().filter_map(|id| self.pictures.get(id).map(|image| (*id, image))).collect()
    }

    /// Ставит клоны иконок в ряд и подгоняет ширину, правый край остаётся на месте.
    /// Левый и правый клик по клону зовут `onCloneClick:` у target; tag кнопки — номер окна
    /// настоящей иконки.
    fn render(&self, mtm: MainThreadMarker, target: &AnyObject) {
        let icons = self.visible();
        if self.update_in_place(&icons) {
            return;
        }
        let content = NSView::new(mtm);
        let mut x = PANEL_PADDING;
        for (id, image) in &icons {
            let size = image.size();
            let view: Retained<CloneButton> = unsafe {
                msg_send![CloneButton::class(), buttonWithImage: &***image, target: target, action: sel!(onCloneClick:)]
            };
            view.setBordered(false);
            // Маска иконки красится цветом текста, как в строке; без этого AppKit берёт серый.
            view.setContentTintColor(Some(&NSColor::labelColor()));
            view.setRefusesFirstResponder(true);
            view.setTag(*id as isize);
            let y = ((PANEL_HEIGHT - size.height) / 2.0).max(0.0);
            view.setFrame(NSRect::new(NSPoint::new(x, y), size));
            content.addSubview(&view);
            x += size.width + ICON_SPACING;
        }
        let width = if icons.is_empty() { PANEL_WIDTH } else { x - ICON_SPACING + PANEL_PADDING };
        let frame = self.window.frame();
        let right = frame.origin.x + frame.size.width;
        self.window.setContentView(Some(&content));
        self.window.setFrame_display(
            NSRect::new(NSPoint::new(right - width, frame.origin.y), NSSize::new(width, PANEL_HEIGHT)),
            true,
        );
    }

    /// Меняет картинки в тех же кнопках, если набор и размеры иконок прежние:
    /// пересозданная кнопка теряет клик, пришедшийся на обновление.
    fn update_in_place(&self, icons: &[(u32, &Retained<NSImage>)]) -> bool {
        let Some(content) = self.window.contentView() else { return false };
        let buttons: Vec<Retained<NSButton>> =
            content.subviews().iter().filter_map(|view| view.downcast::<NSButton>().ok()).collect();
        let unchanged = buttons.len() == icons.len()
            && buttons
                .iter()
                .zip(icons)
                .all(|(button, (id, image))| button.tag() as u32 == *id && button.frame().size == image.size());
        if !unchanged {
            return false;
        }
        for (button, (_, image)) in buttons.iter().zip(icons) {
            button.setImage(Some(image));
        }
        true
    }

    pub fn hide(&mut self) {
        self.pending = None;
        self.window.orderOut(None);
    }

    /// Мышь над видимой панелью — для автосворачивания это как мышь на строке меню.
    pub fn contains_mouse(&self) -> bool {
        if !self.window.isVisible() {
            return false;
        }
        let mouse = NSEvent::mouseLocation();
        let frame = self.window.frame();
        mouse.x >= frame.origin.x
            && mouse.x <= frame.origin.x + frame.size.width
            && mouse.y >= frame.origin.y
            && mouse.y <= frame.origin.y + frame.size.height
    }
}
