//! Окна на экране по списку окон macOS: какие окна открыло приложение иконки.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::Message;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{kCGNullWindowID, CGWindowListCopyWindowInfo, CGWindowListOption};
use objc2_foundation::{ns_string, NSArray, NSDictionary, NSNumber, NSString};

/// Окна процесса `pid` над обычными на экране: меню и всплывающие окна его иконки.
pub fn menu_windows_of(pid: i32) -> Vec<u32> {
    let Some(list) = window_list(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID) else {
        return Vec::new();
    };
    list.iter()
        .filter(|info| number(info, ns_string!("kCGWindowOwnerPID")).is_some_and(|owner| owner.intValue() == pid))
        .filter(|info| number(info, ns_string!("kCGWindowLayer")).is_some_and(|layer| layer.intValue() > 0))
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
