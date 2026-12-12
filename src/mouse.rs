//! События ввода для копий: настоящий клик по точке строки меню — запасной путь для приложений,
//! которые открываются только от события мыши (курсор на время клика отвязан от мыши и
//! возвращается на место), и Esc в приложение, чтобы закрыть его всплывающее окно.

use std::thread;
use std::time::Instant;

use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGEvent, CGEventField, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventType, CGKeyCode, CGMouseButton, CGWarpMouseCursorPosition,
};

use std::sync::OnceLock;

use objc2_core_foundation::{kCFBooleanTrue, CFString, CFType};
use objc2_core_graphics::{CGDisplayHideCursor, CGDisplayShowCursor, CGError, CGMainDisplayID};

use crate::tuning::{CLICK_HOLD, CLICK_RELEASE_TIMEOUT, CLICK_SETTLE};

/// Кнопка мыши клика по копии.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// Метка событий мыши самого Nook: перехват кликов мимо меню их пропускает.
pub const NOOK_EVENT: i64 = 0x4E6F6F6B;

/// Кликает кнопкой `button` в `point` (глобальные координаты, верх экрана — 0) и возвращает
/// курсор. Ложь — кнопку мыши так и не отпустили: клик помешал бы руке пользователя.
pub fn click_at(point: CGPoint, button: Button) -> bool {
    if !buttons_released() {
        return false;
    }
    let Some(source) = CGEventSource::new(CGEventSourceStateID::CombinedSessionState) else { return false };
    // Без этого macOS после переноса курсора на четверть секунды глушит настоящую мышь.
    CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
    let home = CGEvent::location(CGEvent::new(Some(&source)).as_deref());
    let hidden = hide_cursor();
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
        CGEvent::set_integer_value_field(event.as_deref(), CGEventField::EventSourceUserData, NOOK_EVENT);
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
        thread::sleep(CLICK_HOLD);
    }
    let _ = CGWarpMouseCursorPosition(home);
    let _ = CGAssociateMouseAndMouseCursorPosition(true);
    if hidden {
        let _ = CGDisplayShowCursor(CGMainDisplayID());
    }
    true
}

/// Ждёт, пока пользователь отпустит кнопки мыши: правый клик по копии срабатывает на нажатии.
fn buttons_released() -> bool {
    let limit = Instant::now() + CLICK_RELEASE_TIMEOUT;
    while objc2_app_kit::NSEvent::pressedMouseButtons() != 0 {
        if Instant::now() > limit {
            return false;
        }
        thread::sleep(CLICK_SETTLE);
    }
    true
}

// Закрытый API WindowServer: без него фоновое приложение не может спрятать курсор.
unsafe extern "C" {
    fn _CGSDefaultConnection() -> i32;
    fn CGSSetConnectionProperty(connection: i32, target: i32, key: &CFString, value: &CFType) -> i32;
}

/// Прячет курсор на время клика, чтобы его перенос на значок не был виден. Истина — спрятан,
/// его надо показать.
fn hide_cursor() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    let allowed = *ALLOWED.get_or_init(|| {
        // SAFETY: соединение процесса с WindowServer и константы CoreFoundation живут всё время
        // процесса; свойство только разрешает прятать курсор из фона.
        unsafe {
            let connection = _CGSDefaultConnection();
            let key = CFString::from_static_str("SetsCursorInBackground");
            CGSSetConnectionProperty(connection, connection, &key, kCFBooleanTrue.expect("kCFBooleanTrue")) == 0
        }
    });
    allowed && CGDisplayHideCursor(CGMainDisplayID()) == CGError::Success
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
