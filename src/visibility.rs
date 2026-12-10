//! Ограничение видимости строки меню: macOS 27 показывает только разрешённые приложения, а
//! остальные прячет и сама сдвигает строку. Механизм — режим экзамена из приватного
//! MenuBarClientCore; его нет — `is_available` ложно, и Nook прячет иконки спейсером.
//!
//! Ограничение живёт, пока его не сняли или пока жив процесс. Смена списка без мигания: новое
//! включается раньше, чем снимается старое.

use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::panic::AssertUnwindSafe;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::exception;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSArray, NSBundle, NSError, NSNumber, NSString};

const FRAMEWORK: &CStr = c"/System/Library/PrivateFrameworks/MenuBarClientCore.framework/MenuBarClientCore";
const CONFIGURATION: &CStr = c"MBAssessmentModeConfiguration";
const ASSERTION: &CStr = c"MBAssessmentModeAssertion";
/// Номера системных элементов (часы, Wi-Fi, Пункт управления), которые остаются всегда.
/// Незнакомые номера macOS пропускает.
const SYSTEM_ITEMS: std::ops::Range<i32> = 0..64;
const RTLD_NOW: c_int = 0x2;
const RTLD_LOCAL: c_int = 0x4;

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
}

/// Есть ли механизм на этой macOS. Проверка одна на запуск.
pub fn is_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        if unsafe { dlopen(FRAMEWORK.as_ptr(), RTLD_NOW | RTLD_LOCAL) }.is_null() {
            return false;
        }
        let answers = |class: &CStr, selectors: &[Sel]| {
            AnyClass::get(class).is_some_and(|class| selectors.iter().all(|&s| class.instance_method(s).is_some()))
        };
        answers(CONFIGURATION, &[sel!(initWithAllowedSystemItems:allowedBundleIdentifiers:)])
            && answers(ASSERTION, &[sel!(activateWithConfiguration:completionHandler:), sel!(invalidate)])
    })
}

/// Держать ограничение: видны системные элементы, сам Nook и приложения `bundles`. `done`
/// получает ответ macOS на главном потоке. Тот же список уже держится — ответ сразу; новый
/// заказ поверх незавершённого забирает и его ожидающих. Отказ снимает ограничение целиком,
/// чтобы иконки не остались спрятанными.
pub fn hold(bundles: Vec<String>, done: impl FnOnce(bool) + 'static) {
    let order = STATE.with_borrow_mut(|state| {
        let same = state.wanted.as_ref() == Some(&bundles);
        if same && state.waiting.is_empty() && state.held.is_some() {
            return Err(done);
        }
        state.waiting.push(Box::new(done));
        if same {
            return Ok(None);
        }
        state.generation += 1;
        state.wanted = Some(bundles.clone());
        mark_changed();
        Ok(Some(state.generation))
    });
    let generation = match order {
        Err(done) => return done(true),
        Ok(None) => return,
        Ok(Some(generation)) => generation,
    };
    if let Err(reason) = activate(&bundles, generation) {
        log::warn!("visibility: не включилось: {reason}");
        landed(generation, None);
    }
}

/// Снять ограничение: строка снова целиком.
pub fn release() {
    let old = STATE.with_borrow_mut(|state| {
        if state.wanted.is_some() || state.held.is_some() {
            mark_changed();
        }
        state.generation += 1;
        state.wanted = None;
        state.waiting.clear();
        state.held.take()
    });
    if let Some(old) = old {
        invalidate(&old);
    }
}

/// Когда список последний раз менялся: после смены macOS ещё двигает иконки, а Accessibility
/// уже показывает их на новых местах.
static CHANGED: Mutex<Option<Instant>> = Mutex::new(None);

fn mark_changed() {
    if let Ok(mut changed) = CHANGED.lock() {
        *changed = Some(Instant::now());
    }
}

/// Список не менялся с момента за `settle` до `since` и позже: иконки строки стояли на местах.
pub fn calm_since(since: Instant, settle: Duration) -> bool {
    CHANGED.lock().map_or(true, |changed| changed.is_none_or(|at| at + settle <= since))
}

/// Список приложений, который держится или вот-вот начнёт; `None` — ограничения нет.
pub fn wanted() -> Option<Vec<String>> {
    STATE.with_borrow(|state| state.wanted.clone())
}

#[derive(Default)]
struct State {
    /// Включённое ограничение.
    held: Option<Retained<AnyObject>>,
    /// Последний заказанный список.
    wanted: Option<Vec<String>>,
    /// Номер последнего заказа: поздний ответ на старый заказ снимает себя сам.
    generation: u64,
    /// Кто ждёт ответа на последний заказ.
    waiting: Vec<Box<dyn FnOnce(bool)>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Ограничение, ответ на которое пришёл не с главного потока.
struct Landed(Option<Retained<AnyObject>>);
// SAFETY: объект только переносится на главный поток и дальше трогается лишь там.
unsafe impl Send for Landed {}

impl Landed {
    /// Целиком, а не по полю: замыкание должно захватить сам `Landed`, а не его поле.
    fn into_inner(self) -> Option<Retained<AnyObject>> {
        self.0
    }
}

fn activate(bundles: &[String], generation: u64) -> Result<(), String> {
    let own = NSBundle::mainBundle().bundleIdentifier();
    let names: Vec<Retained<NSString>> =
        own.into_iter().chain(bundles.iter().map(|bundle| NSString::from_str(bundle))).collect();
    let numbers: Vec<Retained<NSNumber>> = SYSTEM_ITEMS.map(NSNumber::new_i32).collect();
    let names = NSArray::from_retained_slice(&names);
    let numbers = NSArray::from_retained_slice(&numbers);
    let configuration_class = AnyClass::get(CONFIGURATION).ok_or("нет класса настройки")?;
    let assertion_class = AnyClass::get(ASSERTION).ok_or("нет класса ограничения")?;
    exception::catch(AssertUnwindSafe(|| unsafe {
        let configuration: Allocated<AnyObject> = msg_send![configuration_class, alloc];
        let configuration: Option<Retained<AnyObject>> = msg_send![
            configuration,
            initWithAllowedSystemItems: &*numbers,
            allowedBundleIdentifiers: &*names
        ];
        let assertion: Option<Retained<AnyObject>> = msg_send![assertion_class, new];
        let (Some(configuration), Some(assertion)) = (configuration, assertion) else {
            return Err("не создалась настройка".to_string());
        };
        let answered = assertion.clone();
        let handler = RcBlock::new(move |error: *mut NSError| {
            if let Some(error) = error.as_ref() {
                log::warn!("visibility: macOS отказала: {}", error.localizedDescription());
            }
            let landed_assertion = Landed(error.is_null().then(|| answered.clone()));
            DispatchQueue::main().exec_async(move || {
                landed(generation, landed_assertion.into_inner());
            });
        });
        let _: () = msg_send![&assertion, activateWithConfiguration: &*configuration, completionHandler: &*handler];
        Ok(())
    }))
    .map_err(|error| format!("исключение: {error:?}"))?
}

/// Ответ macOS на заказ `generation`: ограничение включилось (`Some`) или нет.
fn landed(generation: u64, assertion: Option<Retained<AnyObject>>) {
    let (stale, waiting, ok) = STATE.with_borrow_mut(|state| {
        if generation != state.generation {
            return (assertion, Vec::new(), false);
        }
        let waiting = std::mem::take(&mut state.waiting);
        match assertion {
            Some(new) => (state.held.replace(new), waiting, true),
            None => {
                state.wanted = None;
                (state.held.take(), waiting, false)
            }
        }
    });
    if let Some(stale) = stale {
        invalidate(&stale);
    }
    for done in waiting {
        done(ok);
    }
}

fn invalidate(assertion: &AnyObject) {
    let result = exception::catch(AssertUnwindSafe(|| unsafe {
        let _: () = msg_send![assertion, invalidate];
    }));
    if let Err(error) = result {
        log::warn!("visibility: снятие бросило {error:?}");
    }
}
