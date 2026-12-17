//! Чтение строки меню на macOS 27. Строку рисует системный процесс MenuBarAgent, у иконок нет
//! своих окон. Место каждой нарисованной иконки — ячейка в его окнах Accessibility; свои
//! элементы Nook знает сам. Иконки за системной `»` и спрятанные не нарисованы.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_app_kit::NSRunningApplication;
use objc2_application_services::{AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFArray, CFBoolean, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;

use crate::tuning::{APP_SLOT_TOLERANCE, AX_TIMEOUT, OWN_SLOT_TOLERANCE};

const AGENT_BUNDLE: &str = "com.apple.MenuBarAgent";
/// Системная `»`: за ней иконки, которым не хватило места.
const OVERFLOW_ID: &str = "menu-bar-overflow-indicator";
/// Та же `»`, нажатая: спрятанные иконки стоят левее чёлки и нарисованы.
const OVERFLOW_EXPANDED_ID: &str = "menu-bar-overflow-indicator-expanded";

/// Иконка строки меню: имя, ключ, процесс, левый край и ширина в pt, нарисована ли.
/// - Имя — autosave у своих элементов Nook и идентификатор у системных значков, у остальных пусто.
/// - Ключ узнаёт иконку между чтениями: приложение и номер его иконки слева направо.
#[derive(Clone, Debug, PartialEq)]
pub struct IconWindow {
    pub name: String,
    pub key: String,
    pub pid: i32,
    pub x: f64,
    pub width: f64,
    pub onscreen: bool,
}

/// Ячейка окна MenuBarAgent: левый край, ширина, процесс-владелец и идентификатор значка.
struct Cell {
    x: f64,
    width: f64,
    pid: i32,
    identifier: Option<String>,
}

/// Все иконки строки меню слева направо: нарисованные и свои элементы Nook.
pub fn icon_layout() -> Vec<IconWindow> {
    let own_pid = std::process::id() as i32;
    let (cells, overflow_right) = cells();
    // Левее `»` иконки не нарисованы, хотя Accessibility отдаёт их прежние рамки.
    let drawn = |x: f64| overflow_right.is_none_or(|right| x >= right);
    let mut others: Vec<&Cell> = cells.iter().filter(|cell| cell.pid != own_pid).collect();
    others.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut icons: Vec<IconWindow> = Vec::new();
    for cell in others {
        let name = cell.identifier.clone().unwrap_or_default();
        let app = if name.is_empty() { app_name(cell.pid) } else { name.clone() };
        let index = icons.iter().filter(|icon| icon.key.starts_with(&format!("{app}#"))).count();
        icons.push(IconWindow {
            name,
            key: format!("{app}#{index}"),
            pid: cell.pid,
            x: cell.x,
            width: cell.width,
            onscreen: drawn(cell.x),
        });
    }
    for (name, x, width) in crate::controller::own_items() {
        let onscreen = drawn(x) && cells.iter().any(|cell| cell.pid == own_pid && (cell.x - x).abs() <= OWN_SLOT_TOLERANCE);
        icons.push(IconWindow { name: name.into(), key: name.into(), pid: own_pid, x, width, onscreen });
    }
    icons.sort_by(|a, b| a.x.total_cmp(&b.x));
    icons
}

/// Имя приложения для ключа иконки: bundle id, иначе имя процесса.
fn app_name(pid: i32) -> String {
    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else { return format!("pid{pid}") };
    app.bundleIdentifier()
        .or_else(|| app.localizedName())
        .map(|name| name.to_string())
        .unwrap_or_else(|| format!("pid{pid}"))
}

/// Системная `»`: её рамка и нажата ли она. `None` — все иконки влезли.
pub fn overflow() -> Option<(CGRect, bool)> {
    let app = agent_app()?;
    let item = overflow_item(&app)?;
    let id = attribute(&item, "AXIdentifier")?.downcast::<CFString>().ok()?.to_string();
    Some((rect(&item)?, id == OVERFLOW_EXPANDED_ID))
}

/// Нажимает системную `»`: первое нажатие выводит спрятанные иконки левее чёлки, второе прячет.
pub fn press_overflow() -> bool {
    let Some(item) = agent_app().and_then(|app| overflow_item(&app)) else { return false };
    unsafe { item.perform_action(&CFString::from_static_str("AXPress")) }.0 == 0
}

/// Выводит приложение `pid` вперёд вместе с его главным окном. Ложь — приложение не приняло.
pub fn focus_app(pid: i32) -> bool {
    let app = unsafe { AXUIElement::new_application(pid) };
    unsafe { app.set_messaging_timeout(AX_TIMEOUT) };
    let front = unsafe { app.set_attribute_value(&CFString::from_static_str("AXFrontmost"), CFBoolean::new(true)) };
    if let Some(window) = attribute(&app, "AXMainWindow").and_then(|window| window.downcast::<AXUIElement>().ok()) {
        unsafe { window.perform_action(&CFString::from_static_str("AXRaise")) };
    }
    front.0 == 0
}

/// Процесс, чей элемент система отдаёт под точкой `point`. `None` — под точкой пусто: значок
/// уже нарисован, но клик в него ещё не дойдёт.
pub fn owner_at(point: CGPoint) -> Option<i32> {
    let system = unsafe { AXUIElement::new_system_wide() };
    unsafe { system.set_messaging_timeout(AX_TIMEOUT) };
    let mut found: *const AXUIElement = std::ptr::null();
    let hit = unsafe { system.copy_element_at_position(point.x as f32, point.y as f32, NonNull::from(&mut found)) };
    // SAFETY: AXUIElementCopyElementAtPosition отдаёт элемент с +1, его забирает CFRetained.
    let element = NonNull::new(found as *mut AXUIElement).map(|element| unsafe { CFRetained::from_raw(element) })?;
    let mut owner: i32 = 0;
    (hit.0 == 0 && unsafe { element.pid(NonNull::from(&mut owner)) }.0 == 0).then_some(owner)
}

/// Открыто ли меню иконки номер `index` приложения `pid`: иконка выбрана или её AXMenu имеет
/// размер. AXMenu висит под иконкой всегда, у закрытого меню он 0×0. Меню NSMenu не всегда
/// видно в списке окон приложения.
pub fn app_item_open(pid: i32, index: usize) -> bool {
    let state = app_item_state(pid, index);
    state.selected || state.menu
}

/// Что значок приложения говорит о себе: выделен ли он и показано ли под ним меню с размером.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemState {
    pub selected: bool,
    pub menu: bool,
}

/// Состояние иконки номер `index` приложения `pid`; значка нет — ничего не выделено.
pub fn app_item_state(pid: i32, index: usize) -> ItemState {
    let Some(item) = app_item(pid, index) else { return ItemState::default() };
    let selected = attribute(&item, "AXSelected")
        .and_then(|value| value.downcast::<CFBoolean>().ok())
        .is_some_and(|value| value.as_bool());
    ItemState { selected, menu: menu_shown(&item) }
}

fn menu_shown(item: &AXUIElement) -> bool {
    children(item, "AXChildren").iter().any(|child| {
        let is_menu = attribute(child, "AXRole")
            .and_then(|role| role.downcast::<CFString>().ok())
            .is_some_and(|role| role.to_string() == "AXMenu");
        is_menu && rect(child).is_some_and(|rect| rect.size.width > 0.0 && rect.size.height > 0.0)
    })
}

/// Сколько значков приложение `pid` сообщает о себе в своём AXExtrasMenuBar — даже спрятанное.
/// `None` — приложение о значках молчит (Google Drive) или не ответило.
pub fn reported_items(pid: i32) -> Option<usize> {
    let bar = extras_bar(pid)?;
    Some(children(&bar, "AXChildren").len())
}

/// Иконка номер `index` (слева направо) приложения `pid` в его AXExtrasMenuBar.
fn app_item(pid: i32, index: usize) -> Option<CFRetained<AXUIElement>> {
    let bar = extras_bar(pid)?;
    let mut items: Vec<(f64, CFRetained<AXUIElement>)> =
        children(&bar, "AXChildren").into_iter().map(|item| (rect(&item).map_or(0.0, |rect| rect.origin.x), item)).collect();
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    items.into_iter().nth(index).map(|(_, item)| item)
}

/// Высота строки меню: высота окна MenuBarAgent.
pub fn bar_height() -> Option<f64> {
    let app = agent_app()?;
    children(&app, "AXWindows").iter().find_map(|window| rect(window)).map(|rect| rect.size.height).filter(|height| *height > 0.0)
}

fn agent_app() -> Option<CFRetained<AXUIElement>> {
    let agent = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(AGENT_BUNDLE)).firstObject()?;
    let app = unsafe { AXUIElement::new_application(agent.processIdentifier()) };
    unsafe { app.set_messaging_timeout(AX_TIMEOUT) };
    Some(app)
}

/// Элемент `»` в строке MenuBarAgent, нажатой или нет.
fn overflow_item(agent: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    let bar = attribute(agent, "AXExtrasMenuBar")?.downcast::<AXUIElement>().ok()?;
    children(&bar, "AXChildren").into_iter().find(|item| {
        attribute(item, "AXIdentifier")
            .and_then(|id| id.downcast::<CFString>().ok())
            .is_some_and(|id| id.to_string().starts_with(OVERFLOW_ID))
    })
}

/// Ячейки окна MenuBarAgent, нарисованного сейчас, и правый край системной `»`, если она есть.
fn cells() -> (Vec<Cell>, Option<f64>) {
    let Some(agent) = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(AGENT_BUNDLE)).firstObject() else {
        log::warn!("MenuBarAgent не найден");
        return (Vec::new(), None);
    };
    let app = unsafe { AXUIElement::new_application(agent.processIdentifier()) };
    unsafe { app.set_messaging_timeout(AX_TIMEOUT) };
    let agent_pid = agent.processIdentifier();
    let windows: Vec<Vec<Cell>> = children(&app, "AXWindows").iter().map(|window| window_cells(window, agent_pid)).collect();
    (live_window(windows, agent_pid, extras_x), overflow_right(&app))
}

/// Ячейки одного окна MenuBarAgent слева направо по документу; одинаковые берутся один раз.
fn window_cells(window: &AXUIElement, agent_pid: i32) -> Vec<Cell> {
    let mut cells: Vec<Cell> = Vec::new();
    for slot in children(window, "AXChildren") {
        let Some(slot_rect) = rect(&slot) else { continue };
        let (x, width) = (slot_rect.origin.x, slot_rect.size.width);
        let Some(owner) = children(&slot, "AXChildren").into_iter().next() else { continue };
        let mut pid = 0;
        if unsafe { owner.pid(NonNull::from(&mut pid)) }.0 != 0 || width <= 0.0 || x < 0.0 {
            continue;
        }
        if cells.iter().any(|cell| cell.pid == pid && cell.x == x) {
            continue;
        }
        let identifier = (pid == agent_pid).then(|| system_identifier(&owner)).flatten();
        cells.push(Cell { x, width, pid, identifier });
    }
    cells
}

/// Окно, которое сейчас нарисовано. Окон у MenuBarAgent несколько, и остальные отстают от строки:
/// значки в них стоят на старых местах. Нарисованное — то, чьи ячейки больше всех совпадают с
/// местами, которые значки приложений сообщают сами (`reported`); системные значки не в счёт.
fn live_window(windows: Vec<Vec<Cell>>, agent_pid: i32, reported: impl Fn(i32) -> Vec<f64>) -> Vec<Cell> {
    let mut known: HashMap<i32, Vec<f64>> = HashMap::new();
    let mut score = |cells: &[Cell]| {
        cells
            .iter()
            .filter(|cell| cell.pid != agent_pid)
            .filter(|cell| {
                let places = known.entry(cell.pid).or_insert_with(|| reported(cell.pid));
                places.iter().any(|x| (x - cell.x).abs() <= APP_SLOT_TOLERANCE)
            })
            .count()
    };
    let scores: Vec<usize> = windows.iter().map(|cells| score(cells)).collect();
    let best = scores.iter().enumerate().max_by_key(|(index, score)| (**score, std::cmp::Reverse(*index))).map(|(index, _)| index);
    best.and_then(|index| windows.into_iter().nth(index)).unwrap_or_default()
}

/// Левые края значков, которые приложение `pid` сообщает о себе в своём AXExtrasMenuBar.
fn extras_x(pid: i32) -> Vec<f64> {
    let Some(bar) = extras_bar(pid) else { return Vec::new() };
    children(&bar, "AXChildren").iter().filter_map(|item| rect(item)).map(|rect| rect.origin.x).collect()
}

/// AXExtrasMenuBar приложения `pid`: его значки строки меню, как он их видит сам.
fn extras_bar(pid: i32) -> Option<CFRetained<AXUIElement>> {
    let app = unsafe { AXUIElement::new_application(pid) };
    unsafe { app.set_messaging_timeout(AX_TIMEOUT) };
    attribute(&app, "AXExtrasMenuBar")?.downcast::<AXUIElement>().ok()
}

/// Правый край системной `»` в строке MenuBarAgent: её нет, когда все иконки влезли.
fn overflow_right(agent: &AXUIElement) -> Option<f64> {
    let bar = attribute(agent, "AXExtrasMenuBar")?.downcast::<AXUIElement>().ok()?;
    children(&bar, "AXChildren").iter().find_map(|item| {
        let id = attribute(item, "AXIdentifier")?.downcast::<CFString>().ok()?;
        (id.to_string() == OVERFLOW_ID).then(|| rect(item)).flatten().map(|rect| rect.origin.x + rect.size.width)
    })
}

/// Идентификатор системного значка (`com.apple.menuextra.clock`) под ячейкой MenuBarAgent.
fn system_identifier(element: &AXUIElement) -> Option<String> {
    if let Some(id) = attribute(element, "AXIdentifier").and_then(|value| value.downcast::<CFString>().ok()) {
        return Some(id.to_string());
    }
    children(element, "AXChildren").iter().find_map(|child| system_identifier(child))
}

/// Элементы-дети `element` по атрибуту-массиву `name`.
pub(crate) fn children(element: &AXUIElement, name: &'static str) -> Vec<CFRetained<AXUIElement>> {
    let Some(list) = attribute(element, name).and_then(|value| value.downcast::<CFArray>().ok()) else {
        return Vec::new();
    };
    // SAFETY: атрибут — массив AXUIElement, он держит элементы, пока жив; retain берёт свою ссылку.
    (0..list.count())
        .filter_map(|index| NonNull::new(unsafe { list.value_at_index(index) } as *mut AXUIElement))
        .map(|item| unsafe { CFRetained::retain(item) })
        .collect()
}

/// Значение атрибута `name` элемента.
pub(crate) fn attribute(element: &AXUIElement, name: &'static str) -> Option<CFRetained<CFType>> {
    let mut value: *const CFType = std::ptr::null();
    let error = unsafe {
        element.copy_attribute_value(&CFString::from_static_str(name), NonNull::from(&mut value))
    };
    if error.0 != 0 {
        return None;
    }
    // SAFETY: AXUIElementCopyAttributeValue отдаёт значение с +1, его забирает CFRetained.
    NonNull::new(value as *mut CFType).map(|value| unsafe { CFRetained::from_raw(value) })
}

/// Рамка элемента в глобальных координатах с началом в левом верхнем углу главного экрана.
pub(crate) fn rect(item: &AXUIElement) -> Option<CGRect> {
    let position = attribute(item, "AXPosition")?.downcast::<AXValue>().ok()?;
    let size = attribute(item, "AXSize")?.downcast::<AXValue>().ok()?;
    let mut point = CGPoint::new(0.0, 0.0);
    let mut extent = CGSize::new(0.0, 0.0);
    // SAFETY: тип значения совпадает с типом буфера: CGPoint и CGSize.
    let ok = unsafe {
        position.value(AXValueType::CGPoint, NonNull::from(&mut point).cast::<c_void>())
            && size.value(AXValueType::CGSize, NonNull::from(&mut extent).cast::<c_void>())
    };
    ok.then_some(CGRect::new(point, extent))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT: i32 = 1;

    fn cell(pid: i32, x: f64) -> Cell {
        Cell { x, width: 30.0, pid, identifier: None }
    }

    fn xs(cells: &[Cell]) -> Vec<f64> {
        cells.iter().map(|cell| cell.x).collect()
    }

    #[test]
    fn live_window_is_the_one_matching_apps() {
        let stale = vec![cell(AGENT, 1264.5), cell(10, 966.5), cell(20, 998.5)];
        let live = vec![cell(AGENT, 1264.5), cell(10, 998.5), cell(20, 1030.5)];
        let reported = |pid: i32| match pid {
            10 => vec![997.0],
            20 => vec![1029.0],
            _ => Vec::new(),
        };
        assert_eq!(xs(&live_window(vec![stale, live], AGENT, reported)), vec![1264.5, 998.5, 1030.5]);
    }

    #[test]
    fn equal_windows_give_the_first() {
        let first = vec![cell(10, 100.0)];
        let second = vec![cell(10, 200.0)];
        assert_eq!(xs(&live_window(vec![first, second], AGENT, |_| Vec::new())), vec![100.0]);
    }

    #[test]
    fn no_windows_give_no_cells() {
        assert!(live_window(Vec::new(), AGENT, |_| Vec::new()).is_empty());
    }
}
