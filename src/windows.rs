//! Окна на экране по списку окон macOS: какие окна открыло приложение иконки.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::Message;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{kCGNullWindowID, CGWindowListCopyWindowInfo, CGWindowListOption};
use objc2_foundation::{ns_string, NSArray, NSDictionary, NSNumber, NSString};

/// Окна процесса `pid` над обычными на экране: меню и всплывающие окна его иконки.
pub fn menu_windows_of(pid: i32) -> Vec<u32> {
    windows_of(pid, |layer| layer > 0)
}

/// Уровень окон всплывающих меню: такое меню закрывается кликом мимо само.
const POPUP_MENU_LAYER: i32 = 101;

/// Всплывающие меню процесса `pid` на экране.
pub fn popup_menus_of(pid: i32) -> Vec<u32> {
    windows_of(pid, |layer| layer == POPUP_MENU_LAYER)
}

/// Открыто ли на экране всплывающее меню любого приложения.
pub fn any_popup_menu() -> bool {
    window_list(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID).is_some_and(|list| {
        list.iter().any(|info| {
            number(&info, ns_string!("kCGWindowLayer")).is_some_and(|layer| layer.intValue() == POPUP_MENU_LAYER)
                && number(&info, ns_string!("kCGWindowAlpha")).is_some_and(|alpha| alpha.doubleValue() > 0.0)
        })
    })
}

/// Обычные окна процесса `pid` на экране: окна, которые приложение открывает как программа.
pub fn app_windows_of(pid: i32) -> Vec<u32> {
    windows_of(pid, |layer| layer == 0)
}

/// Лежит ли точка `(x, y)` (верх главного экрана — 0) в видимом окне меню процесса `pid`.
pub fn menu_window_contains(pid: i32, x: f64, y: f64) -> bool {
    let Some(list) = window_list(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID) else {
        return false;
    };
    list.iter()
        .filter(|info| number(info, ns_string!("kCGWindowOwnerPID")).is_some_and(|owner| owner.intValue() == pid))
        .filter(|info| number(info, ns_string!("kCGWindowLayer")).is_some_and(|layer| layer.intValue() > 0))
        .filter(|info| number(info, ns_string!("kCGWindowAlpha")).is_some_and(|alpha| alpha.doubleValue() > 0.0))
        .filter_map(|info| info.objectForKey(ns_string!("kCGWindowBounds"))?.downcast::<NSDictionary>().ok())
        // SAFETY: kCGWindowBounds — словарь со строковыми ключами X, Y, Width, Height.
        .map(|bounds| unsafe { Retained::cast_unchecked::<NSDictionary<NSString, AnyObject>>(bounds) })
        .any(|bounds| {
            let value = |key: &NSString| number(&bounds, key).map_or(0.0, |n| n.doubleValue());
            let (left, top) = (value(ns_string!("X")), value(ns_string!("Y")));
            x >= left && x < left + value(ns_string!("Width")) && y >= top && y < top + value(ns_string!("Height"))
        })
}

fn windows_of(pid: i32, layer_fits: impl Fn(i32) -> bool) -> Vec<u32> {
    let Some(list) = window_list(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID) else {
        return Vec::new();
    };
    list.iter()
        .filter(|info| number(info, ns_string!("kCGWindowOwnerPID")).is_some_and(|owner| owner.intValue() == pid))
        .filter(|info| number(info, ns_string!("kCGWindowLayer")).is_some_and(|layer| layer_fits(layer.intValue())))
        // Закрытое окно приложение может держать на экране прозрачным и потом открыть тот же номер.
        .filter(|info| number(info, ns_string!("kCGWindowAlpha")).is_some_and(|alpha| alpha.doubleValue() > 0.0))
        .filter_map(|info| number(&info, ns_string!("kCGWindowNumber")).map(|n| n.unsignedIntValue()))
        .collect()
}

/// Сведения об окнах из CGWindowListCopyWindowInfo.
fn window_list(
    option: CGWindowListOption,
    id: u32,
) -> Option<Retained<NSArray<NSDictionary<NSString, AnyObject>>>> {
    let list = CGWindowListCopyWindowInfo(option, id)?;
    // SAFETY: CFArray словарей бесшовно приводится к NSArray<NSDictionary>; `list` держит массив.
    let list: &NSArray<NSDictionary<NSString, AnyObject>> =
        unsafe { &*(CFRetained::as_ptr(&list).as_ptr() as *const _) };
    Some(list.retain())
}

fn number(info: &NSDictionary<NSString, AnyObject>, key: &NSString) -> Option<Retained<NSNumber>> {
    info.objectForKey(key)?
        .downcast::<NSNumber>()
        .ok()
}
