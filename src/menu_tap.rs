//! Перехват кликов мимо открытого меню копии. Клик мимо закрывал меню сам, а его отпускание
//! уходило в другое место: приложение ждало отпускания и съедало следующий клик по копии.
//! Здесь нажатие и отпускание глотаются, меню закрывает Esc, пока оно ещё следит за вводом, —
//! без звука ошибки, — а клик дальше делает то же, что сделал бы у macOS: `<` сворачивает
//! строку, другой значок строки открывается повтором клика, клик в окно съеден.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::{mpsc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Instant;

use objc2_core_foundation::{kCFRunLoopCommonModes, CFMachPort, CFRetained, CFRunLoop, CGPoint, CGRect};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};

use crate::mouse::{Button, NOOK_EVENT};
use crate::tuning::{ESCAPE_CLOSE_TIMEOUT, MENU_POLL};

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

static TAP: OnceLock<Option<Tap>> = OnceLock::new();
/// Перехват нужен: у копии открыто меню.
static ARMED: AtomicBool = AtomicBool::new(false);
/// Меню копии видно по последнему опросу ожидания.
static MENU_SHOWN: AtomicBool = AtomicBool::new(false);
/// Кнопки, чьё нажатие проглочено и чьё отпускание надо проглотить: 1 — левая, 2 — правая.
static SWALLOWING: AtomicU8 = AtomicU8::new(0);
/// Клик мимо за это открытие меню уже перехвачен, и Esc отправлен.
static FIRED: AtomicBool = AtomicBool::new(false);
static PID: AtomicI32 = AtomicI32::new(0);
static ZONES: Mutex<Option<Zones>> = Mutex::new(None);

/// Перехват включён на время жизни значения.
pub struct Armed(bool);

impl Drop for Armed {
    fn drop(&mut self) {
        ARMED.store(false, Ordering::SeqCst);
        MENU_SHOWN.store(false, Ordering::SeqCst);
        if self.0 && SWALLOWING.load(Ordering::SeqCst) == 0 {
            set_enabled(false);
        }
    }
}

/// Включает перехват кликов мимо меню приложения `pid`. Перехват не создался — ничего не
/// делает, клики идут как обычно.
pub fn arm(pid: i32, zones: Zones) -> Armed {
    if tap().is_none() {
        return Armed(false);
    }
    PID.store(pid, Ordering::SeqCst);
    *ZONES.lock().unwrap_or_else(PoisonError::into_inner) = Some(zones);
    FIRED.store(false, Ordering::SeqCst);
    MENU_SHOWN.store(true, Ordering::SeqCst);
    ARMED.store(true, Ordering::SeqCst);
    set_enabled(true);
    Armed(true)
}

/// Видно ли сейчас меню копии: закрытое меню клики не перехватывает.
pub fn set_menu_shown(shown: bool) {
    MENU_SHOWN.store(shown, Ordering::SeqCst);
}

/// Клик мимо за это открытие меню перехвачен, и Esc уже отправлен.
pub fn fired() -> bool {
    FIRED.load(Ordering::SeqCst)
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

/// Нажатие, которое закрыло бы меню копии: меню видно, не ⌘ (с ⌘ значки перетаскивают), не
/// событие самого Nook и не внутри окон меню приложения.
fn closes_menu(event: &CGEvent, point: CGPoint) -> bool {
    ARMED.load(Ordering::SeqCst)
        && MENU_SHOWN.load(Ordering::SeqCst)
        && CGEvent::flags(Some(event)).0 & CGEventFlags::MaskCommand.0 == 0
        && CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUserData) != NOOK_EVENT
        && !objc2::rc::autoreleasepool(|_| crate::windows::menu_window_contains(PID.load(Ordering::SeqCst), point.x, point.y))
}

unsafe extern "C-unwind" fn on_event(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _info: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        if ARMED.load(Ordering::SeqCst) {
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
        if !ARMED.load(Ordering::SeqCst) && SWALLOWING.load(Ordering::SeqCst) == 0 {
            set_enabled(false);
        }
        return ptr::null_mut();
    }
    // SAFETY: macOS передаёт живое событие на время вызова.
    let event = unsafe { event.as_ref() };
    let point = CGEvent::location(Some(event));
    if !closes_menu(event, point) {
        return pass;
    }
    SWALLOWING.fetch_or(bit, Ordering::SeqCst);
    // Пока меню закрывается, следующие клики мимо только глотаются.
    if FIRED.swap(true, Ordering::SeqCst) {
        return ptr::null_mut();
    }
    crate::mouse::escape_to(PID.load(Ordering::SeqCst));
    let Some(zones) = *ZONES.lock().unwrap_or_else(PoisonError::into_inner) else { return ptr::null_mut() };
    if contains(&zones.anchor, point) && button == Button::Left {
        crate::controller::on_main(|controller| controller.anchor_tapped());
    } else if contains(&zones.bar, point) && !contains(&zones.own, point) {
        // Клик по другому значку строки при открытом меню у macOS переключает меню: повторяем
        // его, когда меню копии закроется.
        let _ = thread::Builder::new().name("nook-menu-replay".into()).spawn(move || replay(point, button));
    }
    ptr::null_mut()
}

/// Повторяет клик по строке, когда меню копии закрылось. Не закрылось — клик не повторяется.
fn replay(point: CGPoint, button: Button) {
    let limit = Instant::now() + ESCAPE_CLOSE_TIMEOUT;
    while MENU_SHOWN.load(Ordering::SeqCst) {
        if Instant::now() > limit {
            log::warn!("копия: меню не закрылось от Esc — клик по строке не повторяю");
            return;
        }
        thread::sleep(MENU_POLL);
    }
    log::debug!("копия: клик по строке при открытом меню — повторяю его после закрытия");
    crate::mouse::click_at(point, button);
}
