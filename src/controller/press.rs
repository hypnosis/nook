//! Нажатие копии по шагам. Что делать дальше, решает машина состояний (`state.rs`); здесь шаги
//! только выполняют одно действие в фоне и сообщают результат событием с номером нажатия.
//! Свой этап шаг узнаёт из снимка машины: снимок пишет только `dispatch` на главном потоке.

use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use objc2::DefinedClass;
use objc2_core_foundation::CGPoint;

use super::panel::{close_overflow, count_matches, open_overflow, split_key, Kept, ShroudIds};
use super::state::{After, Bar, Effect, Event, Opened, Phase, Press, Reveal};
use super::{on_main, Controller};
use crate::agent::{self, IconWindow};
use crate::layout::{self, app_of};
use crate::mouse::Button;
use crate::tuning::{
    ESCAPE_CLOSE_TIMEOUT, MENU_CLOSED_POLLS, MENU_MAX_OPEN, MENU_POLL, PRESS_APPEAR_TIMEOUT, REVEAL_POLL,
    REVEAL_TIMEOUT, SELECTION_GRACE, SELF_CLOSE_TIMEOUT,
};
use crate::visibility;

/// Данные нажатия, которые нужны шагам: что нажимаем и что нашли.
pub(super) struct Work {
    id: u64,
    key: String,
    /// Сколько значков у приложения по реестру.
    expected: Option<usize>,
    /// Иконка в строке, найденная при проявлении.
    icon: Option<IconWindow>,
    /// Что было у приложения до нажатия.
    before: Option<Before>,
}

impl Work {
    pub(super) fn new(id: u64, key: String, expected: Option<usize>) -> Self {
        Self { id, key, expected, icon: None, before: None }
    }
}

/// Снимок машины для фоновых шагов: номер текущего нажатия, его этап и просьба свернуть.
#[derive(Clone, Copy)]
struct Now {
    id: u64,
    phase: Phase,
    collapse: bool,
}

static NOW: Mutex<Option<Now>> = Mutex::new(None);

fn now() -> Option<Now> {
    *NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Нажатие `id` идёт и свернуть не просили: проявлять и нажимать ещё имеет смысл.
fn wanted(id: u64) -> bool {
    now().is_some_and(|now| now.id == id && !now.collapse)
}

/// Нажатие `id` ждёт закрытия открытого окна.
fn open(id: u64) -> bool {
    now().is_some_and(|now| now.id == id && matches!(now.phase, Phase::Open { .. }))
}

/// Отдаёт событие шага машине на главном потоке.
fn report(event: Event) {
    on_main(move |controller| {
        controller.dispatch(event);
    });
}

/// Итог ожидания окна: наблюдатель узнаёт, что открылось и чьи окна, потом решает машина.
fn report_opened(id: u64, button: Button, opened: Option<(Opened, Vec<u32>)>, event: Event) {
    on_main(move |controller| {
        controller.observe(id, |apps, key, pid| match opened {
            Some((opened, windows)) => apps.opened(key, button, opened, pid, windows),
            None => apps.missed(key, button),
        });
        controller.dispatch(event);
    });
}

/// Закрытие кончилось: наблюдатель узнаёт, осталось ли открытое, потом решает машина.
fn report_closed(id: u64, closed: bool) {
    on_main(move |controller| {
        controller.observe(id, |apps, key, _| apps.closed(key, !closed));
        controller.dispatch(Event::Closed { press: id });
    });
}

impl Controller {
    /// Пишет снимок машины для фоновых шагов. Зовёт только `dispatch`.
    pub(super) fn publish_press(&self, bar: Bar) {
        let press = match bar {
            Bar::Pressing(press) => Some(press),
            _ => None,
        };
        *NOW.lock().unwrap_or_else(PoisonError::into_inner) =
            press.map(|press| Now { id: press.id, phase: press.phase, collapse: press.collapse });
    }

    /// Отдаёт наблюдателю значок нажатия `press`: ключ и процесс.
    fn observe(&self, press: u64, note: impl FnOnce(&mut super::app::Apps, &str, i32)) {
        let work = self.ivars().press.borrow();
        let Some((key, pid)) = work.as_ref().filter(|work| work.id == press).and_then(|work| Some((&work.key, work.icon.as_ref()?.pid)))
        else {
            return;
        };
        note(&mut self.ivars().apps.borrow_mut(), key, pid);
    }

    /// Исполняет шаг нажатия, выбранный машиной.
    pub(super) fn run_press(&self, bar: Bar, effect: Effect) {
        if let Effect::EndPress(after) = effect {
            self.end_press(after);
            return;
        }
        let Bar::Pressing(press) = bar else { return };
        let id = press.id;
        if effect == Effect::Reveal {
            let work = self.press_work(id, press.click.id);
            let found = work.as_ref().map(|work| (work.key.clone(), work.expected));
            *self.ivars().press.borrow_mut() = work;
            match found {
                Some((key, expected)) => self.reveal(press, key, expected),
                None => report(Event::Revealed { press: id, reveal: Reveal::Missing }),
            }
            return;
        }
        let icon = self.ivars().press.borrow().as_ref().filter(|work| work.id == id).and_then(|work| work.icon.clone());
        let Some(icon) = icon else { return };
        let before = self.before(&icon);
        match effect {
            Effect::Click { button } => {
                thread::spawn(move || {
                    let opened = click_and_wait(id, &icon, button, &before);
                    let event = opened_event(id, &icon, &before, opened.as_ref().map(|(opened, _)| *opened));
                    report_opened(id, button, opened, event);
                });
            }
            Effect::Watch => {
                thread::spawn(move || watch_closed(id, &icon, &before));
            }
            Effect::Close { menu } => {
                thread::spawn(move || report_closed(id, close_opened(&icon, &before, menu)));
            }
            Effect::Unreveal => {
                thread::spawn(move || {
                    close_overflow();
                    report(Event::Hidden { press: id });
                });
            }
            _ => {}
        }
    }

    /// Что было у приложения до нажатия: снимается один раз, закрытие сравнивает с тем же.
    fn before(&self, icon: &IconWindow) -> Before {
        let take = || Before::of(icon.pid, index_of(&icon.key));
        let mut work = self.ivars().press.borrow_mut();
        let Some(work) = work.as_mut() else { return take() };
        work.before.get_or_insert_with(take).clone()
    }

    /// Проявляет иконку нажатия: у `<` списком ограничения или из-за `»`.
    fn reveal(&self, press: Press, key: String, expected: Option<usize>) {
        let id = press.id;
        let found = move |reveal: Reveal, icon: Option<IconWindow>| {
            on_main(move |controller| {
                if let Some(work) = controller.ivars().press.borrow_mut().as_mut().filter(|work| work.id == id) {
                    work.icon = icon;
                }
                controller.dispatch(Event::Revealed { press: id, reveal });
            });
        };
        if !press.reveal {
            let (ids, height) = (self.shroud_ids(), self.bar_height());
            thread::spawn(move || {
                let (reveal, icon) = reveal_behind(&key, expected, &ids, height);
                found(reveal, icon);
            });
            return;
        }
        let Some((app, _)) = split_key(&key).map(|(app, index)| (app.to_string(), index)) else {
            report(Event::Revealed { press: id, reveal: Reveal::Missing });
            return;
        };
        self.hide_panel();
        let list = layout::revealed(&self.ivars().sections.borrow(), &app);
        log::debug!("копия: проявляю {app}, кнопка {:?}", press.click.button);
        visibility::hold(list, move |ok| {
            if !ok {
                on_main(move |controller| {
                    controller.restriction_refused();
                    controller.dispatch(Event::Revealed { press: id, reveal: Reveal::Missing });
                });
                return;
            }
            thread::spawn(move || {
                let (reveal, icon) = reveal_at_anchor(id, &key, expected);
                found(reveal, icon);
            });
        });
    }

    /// Нажатие кончилось: не нажатое приложение остаётся у `<`, строка сворачивается или
    /// остаётся, ограничение возвращается к строке.
    fn end_press(&self, after: After) {
        let work = self.ivars().press.take();
        let kept = (after == After::Keep).then_some(work).flatten().and_then(|work| {
            let icon = work.icon?;
            log::debug!("копия: {} не нажалась — оставляю у `<`", work.key);
            // Окна, открытые нажатием, считаются меню приложения: их закрытие отпустит его.
            Kept::new(&icon, work.before)
        });
        *self.ivars().kept.borrow_mut() = kept;
        if after == After::Collapse {
            self.collapse();
        }
        if !self.collapsed() {
            self.apply_restriction();
            self.render_panel();
        }
    }
}

/// Проявление у `<`: ждёт иконку и сверяет число значков приложения с реестром.
fn reveal_at_anchor(id: u64, key: &str, expected: Option<usize>) -> (Reveal, Option<IconWindow>) {
    let icon = wait_revealed(id, key);
    let icons = agent::icon_layout();
    let Some((app, _)) = split_key(key) else { return (Reveal::Missing, None) };
    let own: Vec<&IconWindow> = icons.iter().filter(|icon| icon.onscreen && app_of(icon) == Some(app)).collect();
    if !count_matches(key, own.len(), expected) {
        return match own.first() {
            Some(first) => (Reveal::Mismatch, Some((*first).clone())),
            None => (Reveal::Missing, None),
        };
    }
    match icon {
        Some(icon) => (Reveal::Ready { overflow: false }, Some(icon)),
        None => {
            log::warn!("копия: {key} не проявилась");
            (Reveal::Missing, None)
        }
    }
}

/// Путь авто: иконка уже нарисована или выходит из-за `»`, раскрытой под шторкой.
fn reveal_behind(key: &str, expected: Option<usize>, ids: &ShroudIds, height: f64) -> (Reveal, Option<IconWindow>) {
    let icons = agent::icon_layout();
    let Some(icon) = icons.iter().find(|icon| icon.key == key).cloned() else {
        log::warn!("копия: иконки {key} в строке нет");
        return (Reveal::Missing, None);
    };
    let own = icons.iter().filter(|other| app_of(other).is_some() && app_of(other) == app_of(&icon)).count();
    if !count_matches(key, own, expected) {
        return (Reveal::Mismatch, None);
    }
    if icon.onscreen {
        return (Reveal::Ready { overflow: false }, Some(icon));
    }
    if !open_overflow(ids, height) {
        log::warn!("копия: {key} не нарисована, а `»` нет");
        return (Reveal::Missing, None);
    }
    match agent::icon_layout().into_iter().find(|icon| icon.key == key && icon.onscreen) {
        Some(icon) => (Reveal::Ready { overflow: true }, Some(icon)),
        None => {
            log::warn!("копия: {key} не вышла из-за `»`");
            close_overflow();
            (Reveal::Missing, None)
        }
    }
}

/// Ждёт, пока иконка `key` нарисуется и встанет.
/// Нарисованная, но ещё доезжающая иконка не годится: клик ушёл бы мимо. Годится та, что два
/// чтения подряд стоит на одном месте.
fn wait_revealed(id: u64, key: &str) -> Option<IconWindow> {
    let limit = Instant::now() + REVEAL_TIMEOUT;
    let mut previous: Option<IconWindow> = None;
    while Instant::now() < limit && wanted(id) {
        let icon = agent::icon_layout().into_iter().find(|icon| icon.key == key && icon.onscreen);
        if let (Some(icon), Some(before)) = (&icon, &previous) {
            if icon.x == before.x && icon.width == before.width {
                return Some(icon.clone());
            }
        }
        previous = icon;
        thread::sleep(REVEAL_POLL);
    }
    None
}

/// Событие по итогу ожидания: что открылось — меню, всплывающее окно или окно приложения.
fn opened_event(id: u64, icon: &IconWindow, before: &Before, opened: Option<Opened>) -> Event {
    match opened {
        Some(opened) => {
            log::debug!("копия: {} открыла {opened:?} ({})", icon.key, seen(icon, before));
            Event::Opened { press: id, opened }
        }
        None => {
            log::debug!("копия: {} не открылась ({})", icon.key, seen(icon, before));
            Event::NotOpened { press: id }
        }
    }
}

/// Настоящий клик по середине иконки и ожидание, что он откроет. Клик уходит, только когда
/// значок готов его принять; не готов за срок — клика нет.
fn click_and_wait(id: u64, icon: &IconWindow, button: Button, before: &Before) -> Option<(Opened, Vec<u32>)> {
    let height = agent::bar_height().filter(|height| *height > 0.0)?;
    let center = CGPoint::new(icon.x + icon.width / 2.0, height / 2.0);
    if !wait_clickable(id, icon, center) {
        return None;
    }
    crate::mouse::click_at(center, button).then(|| wait_opened(id, icon, before)).flatten()
}

/// Ждёт, пока система отдаст под точкой клика значок приложения иконки: нарисованный значок
/// первое время пуст для кликов. Ложь — не дождались или нажатие уже не нужно.
fn wait_clickable(id: u64, icon: &IconWindow, point: CGPoint) -> bool {
    let start = Instant::now();
    while wanted(id) && start.elapsed() < REVEAL_TIMEOUT {
        if agent::owner_at(point) == Some(icon.pid) {
            log::debug!("копия: {} готова к клику через {} мс", icon.key, start.elapsed().as_millis());
            return true;
        }
        thread::sleep(REVEAL_POLL);
    }
    log::warn!("копия: {} не готова к клику за {} мс — не кликаю", icon.key, start.elapsed().as_millis());
    false
}

/// Что было у приложения до нажатия: меню и всплывающие окна, обычные окна, выделение значка.
#[derive(Clone)]
pub(super) struct Before {
    menus: Vec<u32>,
    windows: Vec<u32>,
    /// Приложение на переднем плане.
    front: i32,
    /// Значок уже был выделен: такое выделение не новость.
    selected: bool,
}

impl Before {
    /// Снимок приложения `pid` и его иконки номер `index`.
    pub(super) fn of(pid: i32, index: usize) -> Self {
        Self {
            menus: crate::windows::menu_windows_of(pid),
            windows: crate::windows::app_windows_of(pid),
            front: front_pid(),
            selected: agent::app_item_state(pid, index).selected,
        }
    }
}

/// Что видно у приложения иконки против снимка до нажатия: для лога.
fn seen(icon: &IconWindow, before: &Before) -> String {
    let state = agent::app_item_state(icon.pid, index_of(&icon.key));
    let windows: Vec<u32> = crate::windows::menu_windows_of(icon.pid).into_iter().filter(|id| !before.menus.contains(id)).collect();
    let windows_now: Vec<u32> = crate::windows::app_windows_of(icon.pid).into_iter().filter(|id| !before.windows.contains(id)).collect();
    format!(
        "новые окна над обычными {windows:?}, обычные {windows_now:?}, меню {}, выделен {}→{}, впереди {}→{}",
        state.menu,
        before.selected,
        state.selected,
        before.front,
        front_pid()
    )
}

/// Процесс приложения на переднем плане.
fn front_pid() -> i32 {
    objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication().map_or(0, |app| app.processIdentifier())
}

/// Ждёт, пока нажатие что-то откроет, и отдаёт вид и окна открытого. Вид решает уровень окна:
/// обычное окно — окно приложения, окно меню или AXMenu с размером — меню, другое окно над
/// обычными — всплывающее. Выделение значка одно ничего не решает: окно может прийти следующим
/// чтением. Другое приложение на переднем плане — окно, пока свернуть не просили: иначе его
/// вывел клик пользователя.
fn wait_opened(id: u64, icon: &IconWindow, before: &Before) -> Option<(Opened, Vec<u32>)> {
    let (pid, index) = (icon.pid, index_of(&icon.key));
    let fresh = |ids: Vec<u32>, known: &[u32]| -> Vec<u32> { ids.into_iter().filter(|id| !known.contains(id)).collect() };
    let limit = Instant::now() + PRESS_APPEAR_TIMEOUT;
    let mut selected_at = None;
    loop {
        let windows = fresh(crate::windows::app_windows_of(pid), &before.windows);
        if !windows.is_empty() {
            return Some((Opened::Window, windows));
        }
        let menus = fresh(crate::windows::menu_windows_of(pid), &before.menus);
        let popup = crate::windows::popup_menus_of(pid).iter().any(|id| !before.menus.contains(id));
        let state = agent::app_item_state(pid, index);
        if state.menu || popup {
            return Some((Opened::Menu, menus));
        }
        if !menus.is_empty() {
            return Some((Opened::Popover, menus));
        }
        if state.selected && !before.selected && selected_at.get_or_insert_with(Instant::now).elapsed() >= SELECTION_GRACE {
            return Some((Opened::Popover, Vec::new()));
        }
        // Значок помощника открыл основное приложение: на передний план вышел другой процесс.
        let front = front_pid();
        if wanted(id) && front != before.front && front != pid && front != std::process::id() as i32 {
            return Some((Opened::Window, Vec::new()));
        }
        if Instant::now() > limit {
            return None;
        }
        thread::sleep(MENU_POLL);
    }
}

/// Номер иконки приложения из её ключа `app#номер`.
pub(super) fn index_of(key: &str) -> usize {
    key.rsplit_once('#').and_then(|(_, index)| index.parse().ok()).unwrap_or(0)
}

/// Открыто ли что-то у иконки `index` приложения `pid` — только по тому, что видно: меню с
/// размером, новое окно над обычными или выделение, которого до нажатия не было.
pub(super) fn menu_open(pid: i32, index: usize, before: &Before) -> bool {
    let state = agent::app_item_state(pid, index);
    state.menu
        || (state.selected && !before.selected)
        || crate::windows::menu_windows_of(pid).iter().any(|id| !before.menus.contains(id))
}

/// Ждёт, пока закроются меню иконки и все всплывающие окна приложения. Приложения подменяют
/// окно меню на лету, поэтому следим за всеми, а не за одним номером. Машина ушла с этапа
/// ожидания — шаг молча кончается.
fn watch_closed(id: u64, icon: &IconWindow, before: &Before) {
    let (pid, index) = (icon.pid, index_of(&icon.key));
    let limit = Instant::now() + MENU_MAX_OPEN;
    let mut quiet = 0;
    while quiet < MENU_CLOSED_POLLS && Instant::now() < limit {
        if !open(id) {
            return;
        }
        quiet = if menu_open(pid, index, before) { 0 } else { quiet + 1 };
        thread::sleep(MENU_POLL);
    }
    log::debug!("копия: окна приложения закрылись");
    report_closed(id, true);
}

/// Закрывает то, что открыло нажатие, — по клику по `<` или мимо. Меню (`menu`) клик закрывает
/// сам: Esc — только если за срок не закрылось, иначе Esc в приложение без окна даёт звук ошибки.
/// Всплывающее окно от клика мимо не закрывается: ему Esc сразу. Ложь — окна не закрылись.
fn close_opened(icon: &IconWindow, before: &Before, menu: bool) -> bool {
    let (pid, index) = (icon.pid, index_of(&icon.key));
    if menu && wait_closed(pid, index, before, SELF_CLOSE_TIMEOUT) {
        log::debug!("копия: меню закрылось само");
        return true;
    }
    log::debug!("копия: закрываю окна приложения клавишей Esc");
    crate::mouse::escape_to(pid);
    let closed = wait_closed(pid, index, before, ESCAPE_CLOSE_TIMEOUT);
    if !closed {
        log::warn!("копия: окна приложения не закрылись от Esc ({})", seen(icon, before));
    }
    closed
}

/// Ждёт не дольше `limit`, пока у приложения не останется открытого. Ложь — не закрылось.
fn wait_closed(pid: i32, index: usize, before: &Before, limit: Duration) -> bool {
    let limit = Instant::now() + limit;
    while menu_open(pid, index, before) {
        if Instant::now() > limit {
            return false;
        }
        thread::sleep(MENU_POLL);
    }
    true
}
