//! События ввода для копий: настоящий клик по точке строки меню — запасной путь для приложений,
//! которые открываются только от события мыши (курсор на время клика отвязан от мыши и
//! возвращается на место), и Esc в приложение, чтобы закрыть его всплывающее окно.

use std::thread;

use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGEvent, CGEventField, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventType, CGKeyCode, CGMouseButton, CGWarpMouseCursorPosition,
};

use crate::tuning::{CLICK_HOLD, CLICK_SETTLE};

/// Кнопка мыши клика по копии.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// Кликает кнопкой `button` в `point` (глобальные координаты, верх экрана — 0) и возвращает
/// курсор. Ложь — кнопка мыши уже нажата: клик помешал бы руке пользователя.
pub fn click_at(point: CGPoint, button: Button) -> bool {
    if objc2_app_kit::NSEvent::pressedMouseButtons() != 0 {
        return false;
    }
    let Some(source) = CGEventSource::new(CGEventSourceStateID::CombinedSessionState) else { return false };
    // Без этого macOS после переноса курсора на четверть секунды глушит настоящую мышь.
    CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
    let home = CGEvent::location(CGEvent::new(Some(&source)).as_deref());
    let _ = CGAssociateMouseAndMouseCursorPosition(false);
    let _ = CGWarpMouseCursorPosition(point);
    // Перенос курсора не шлёт движения: без него строка меню может не узнать, где курсор.
    let moved = CGEvent::new_mouse_event(Some(&source), CGEventType::MouseMoved, point, CGMouseButton::Left);
    CGEvent::post(CGEventTapLocation::HIDEventTap, moved.as_deref());
    thread::sleep(CLICK_SETTLE);
    let (kinds, mouse_button) = match button {
        Button::Left => ([CGEventType::LeftMouseDown, CGEventType::LeftMouseUp], CGMouseButton::Left),
        Button::Right => ([CGEventType::RightMouseDown, CGEventType::RightMouseUp], CGMouseButton::Right),
    };
    for kind in kinds {
        let event = CGEvent::new_mouse_event(Some(&source), kind, point, mouse_button);
        CGEvent::set_integer_value_field(event.as_deref(), CGEventField::MouseEventClickState, 1);
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
        thread::sleep(CLICK_HOLD);
    }
    let _ = CGWarpMouseCursorPosition(home);
    let _ = CGAssociateMouseAndMouseCursorPosition(true);
    true
}

/// Код клавиши Esc.
const ESCAPE: CGKeyCode = 53;

/// Нажимает Esc в приложении `pid`, не трогая мышь и активное приложение.
pub fn escape_to(pid: i32) {
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(None, ESCAPE, down);
        CGEvent::post_to_pid(pid, event.as_deref());
    }
}
