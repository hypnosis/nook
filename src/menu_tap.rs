//! Перехват кликов мимо открытого меню копии. Клик мимо закрывал меню сам, а его отпускание
//! уходило в другое место: приложение ждало отпускания и съедало следующий клик по копии.
//! Здесь нажатие и отпускание глотаются, меню закрывает Esc, пока оно ещё следит за вводом, —
//! без звука ошибки, — а клик дальше делает то же, что сделал бы у macOS: `<` сворачивает
//! строку, другой значок строки открывается повтором клика, клик в окно съеден.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Mutex, OnceLock, PoisonError};
use std::thread;

use objc2_core_foundation::{kCFRunLoopCommonModes, CFMachPort, CFRetained, CFRunLoop, CGPoint, CGRect};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};

use crate::mouse::{Button, NOOK_EVENT};

/// Порт перехвата: создаётся один раз и живёт до выхода из Nook.
struct Tap(CFRetained<CFMachPort>);

// SAFETY: порт перехвата CoreFoundation потокобезопасен; CGEventTapEnable разрешено звать из
// любого потока.
unsafe impl Send for Tap {}
unsafe impl Sync for Tap {}

/// Места строки, где клик значит своё: `<`, значок самого приложения и вся строка экрана.
#[derive(Clone, Copy)]
pub struct Zones {
    pub anchor: CGRect,
    pub own: CGRect,
    pub bar: CGRect,
}

/// Открытое меню копии, которое перехватывает клики мимо: нажатие, приложение и зоны строки.
#[derive(Clone, Copy)]
pub struct View {
    pub press: u64,
    pub pid: i32,
    pub zones: Zones,
}

static TAP: OnceLock<Option<Tap>> = OnceLock::new();
/// Снимок машины состояний: пишет только она, перехват читает.
static VIEW: Mutex<Option<View>> = Mutex::new(None);
/// Кнопки, чьё нажатие проглочено и чьё отпускание надо проглотить: 1 — левая, 2 — правая.
static SWALLOWING: AtomicU8 = AtomicU8::new(0);
/// Нажатие, для которого клик мимо уже перехвачен и Esc отправлен: следующие клики только
/// глотаются, пока машина не узнала о первом.
static FIRED: AtomicU64 = AtomicU64::new(0);

fn view() -> Option<View> {
    *VIEW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Открытое меню копии, которое сейчас перехватывает клики мимо; `None` — перехват не нужен.
/// Зовёт только машина состояний. Перехват не создался — клики идут как обычно.
pub fn set_view(next: Option<View>) {
    if next.is_some() && tap().is_none() {
        return;
    }
    *VIEW.lock().unwrap_or_else(PoisonError::into_inner) = next;
    if next.is_some() {
        set_enabled(true);
    } else if SWALLOWING.load(Ordering::SeqCst) == 0 {
        set_enabled(false);
    }
}

fn set_enabled(enabled: bool) {
    if let Some(Some(tap)) = TAP.get() {
        CGEvent::tap_enable(&tap.0, enabled);
    }
}

/// Перехват, созданный при первом вызове в своём потоке. `None` — macOS его не дала.
fn tap() -> Option<&'static Tap> {
    TAP.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        let spawned = thread::Builder::new().name("nook-menu-tap".into()).spawn(move || {
            let Some(port) = create() else {
                let _ = sender.send(None);
                return;
            };
            let source = CFMachPort::new_run_loop_source(None, Some(&port), 0);
            let (Some(source), Some(run_loop)) = (source, CFRunLoop::current()) else {
                let _ = sender.send(None);
                return;
            };
            // SAFETY: системная константа режима цикла, живёт всё время процесса.
            run_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
            CGEvent::tap_enable(&port, false);
            let _ = sender.send(Some(Tap(port)));
            CFRunLoop::run();
        });
        if spawned.is_err() {
            return None;
        }
        let tap = receiver.recv().ok().flatten();
        if tap.is_none() {
            log::warn!("перехват кликов мимо меню копии не создан — меню закрывается как обычно");
        }
        tap
    })
    .as_ref()
}

fn create() -> Option<CFRetained<CFMachPort>> {
    let mask: CGEventMask = [
        CGEventType::LeftMouseDown,
        CGEventType::LeftMouseUp,
        CGEventType::RightMouseDown,
        CGEventType::RightMouseUp,
    ]
    .iter()
    .fold(0, |mask, kind| mask | (1 << kind.0));
    // SAFETY: обработчик — функция без состояния, `user_info` не используется.
    unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            mask,
            Some(on_event),
            ptr::null_mut(),
        )
    }
}

fn contains(rect: &CGRect, point: CGPoint) -> bool {
    point.x >= rect.origin.x
        && point.x < rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y < rect.origin.y + rect.size.height
}

/// Нажатие, которое закрыло бы меню копии `view`: не ⌘ (с ⌘ значки перетаскивают), не событие
/// самого Nook и не внутри окон меню приложения.
fn closes_menu(event: &CGEvent, point: CGPoint, view: &View) -> bool {
    CGEvent::flags(Some(event)).0 & CGEventFlags::MaskCommand.0 == 0
        && CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUserData) != NOOK_EVENT
        && !objc2::rc::autoreleasepool(|_| crate::windows::menu_window_contains(view.pid, point.x, point.y))
}

unsafe extern "C-unwind" fn on_event(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _info: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        if view().is_some() {
            set_enabled(true);
        }
        return pass;
    }
    let (bit, button) = match kind {
        CGEventType::LeftMouseDown | CGEventType::LeftMouseUp => (1, Button::Left),
        CGEventType::RightMouseDown | CGEventType::RightMouseUp => (2, Button::Right),
        _ => return pass,
    };
    if kind == CGEventType::LeftMouseUp || kind == CGEventType::RightMouseUp {
        if SWALLOWING.fetch_and(!bit, Ordering::SeqCst) & bit == 0 {
            return pass;
        }
        if view().is_none() && SWALLOWING.load(Ordering::SeqCst) == 0 {
            set_enabled(false);
        }
        return ptr::null_mut();
    }
    // SAFETY: macOS передаёт живое событие на время вызова.
    let event = unsafe { event.as_ref() };
    let point = CGEvent::location(Some(event));
    let Some(view) = view().filter(|view| closes_menu(event, point, view)) else { return pass };
    SWALLOWING.fetch_or(bit, Ordering::SeqCst);
    // Пока меню закрывается, следующие клики мимо только глотаются.
    if FIRED.swap(view.press, Ordering::SeqCst) == view.press {
        return ptr::null_mut();
    }
    crate::mouse::escape_to(view.pid);
    let (zones, press) = (view.zones, view.press);
    let anchor = contains(&zones.anchor, point) && button == Button::Left;
    // Клик по другому значку строки при открытом меню у macOS переключает меню: он повторится,
    // когда меню копии закроется.
    let elsewhere = !anchor && contains(&zones.bar, point) && !contains(&zones.own, point);
    let replay = elsewhere.then_some((point, button));
    crate::controller::on_main(move |controller| controller.menu_tapped(press, anchor, replay));
    ptr::null_mut()
}
