//! Глобальный монитор мыши для автосворачивания.
//!
//! Пока включён, на каждое движение мыши дёргает у контроллера `onMouseMoved`, на нажатие
//! кнопки мыши в чужом приложении — `onMouseClicked`; контроллер сам решает, взвести таймер
//! или свернуть строку. Вся логика таймера живёт в контроллере;
//! здесь только подписка на события мыши и её снятие.
//!
//! Монитор пассивный (NSEvent global monitor) — наблюдает позицию, не перехватывает
//! события, не требует Accessibility. Ховер НЕ разворачивает: следим лишь за уходом.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::MainThreadMarker;
use objc2::msg_send;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventType, NSScreen};

use crate::tuning::MENU_BAR_STRIP;

/// Мышь сейчас в полосе menu bar активного (верхнего) экрана?
pub fn mouse_in_menu_bar_strip(mtm: MainThreadMarker) -> bool {
    let mouse = NSEvent::mouseLocation();
    let Some(screen) = NSScreen::mainScreen(mtm) else {
        return false;
    };
    let frame = screen.frame();
    // Координаты экрана: Y растёт вверх, top — верхняя кромка строки меню.
    let top = frame.origin.y + frame.size.height;
    mouse.y >= top - MENU_BAR_STRIP && mouse.y <= top
}

/// Ручка глобального монитора мыши. Хранить обязательно — иначе монитор снимается.
pub struct MouseMonitor {
    monitor_handle: Option<Retained<AnyObject>>,
}

impl MouseMonitor {
    /// Подписывается на движения и нажатия мыши в других приложениях. Окна Nook сюда не
    /// попадают: глобальный монитор видит только чужие события.
    /// `target` (контроллер) живёт всё время работы приложения.
    pub fn start(target: Retained<AnyObject>) -> Self {
        // SAFETY: `target` — контроллер, он отвечает на `onMouseMoved` и `onMouseClicked`;
        // событие живо, пока идёт вызов.
        let handler = RcBlock::new(move |event: core::ptr::NonNull<NSEvent>| unsafe {
            match event.as_ref().r#type() {
                NSEventType::LeftMouseDown | NSEventType::RightMouseDown => {
                    let _: () = msg_send![&*target, onMouseClicked];
                }
                _ => {
                    let _: () = msg_send![&*target, onMouseMoved];
                }
            }
        });
        let monitor_handle = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::MouseMoved | NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown,
            &handler,
        );
        Self { monitor_handle }
    }

    /// Снимает монитор.
    pub fn stop(&mut self) {
        if let Some(handle) = self.monitor_handle.take() {
            unsafe { NSEvent::removeMonitor(&handle) };
        }
    }
}
