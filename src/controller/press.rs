//! Нажатие копии по шагам. Что делать дальше, решает машина состояний (`state.rs`); здесь шаги
//! только выполняют одно действие в фоне и сообщают результат событием с номером нажатия.
//! Свой этап шаг узнаёт из снимка машины: снимок пишет только `dispatch` на главном потоке.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use objc2::DefinedClass;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use super::panel::{close_overflow, count_matches, open_overflow, split_key, Kept, ShroudIds};
use super::state::{After, Attempt, Bar, Effect, Event, Opened, Phase, Press, Reveal};
use super::{on_main, Controller};
use crate::agent::{self, IconWindow};
use crate::layout::{self, app_of};
use crate::mouse::Button;
use crate::tuning::{
    ESCAPE_CLOSE_TIMEOUT, MENU_CLOSED_POLLS, MENU_MAX_OPEN, MENU_POLL, PRESS_APPEAR_TIMEOUT, REVEAL_TIMEOUT,
    SELF_CLOSE_TIMEOUT,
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
    /// Где клик мимо открытого меню значит своё.
    zones: Option<crate::menu_tap::Zones>,
    /// Клик по другому значку строки, пойманный при открытом меню: повторится, когда меню
    /// закроется.
    replay: Option<(CGPoint, Button)>,
}

impl Work {
    pub(super) fn new(id: u64, key: String, expected: Option<usize>) -> Self {
        Self { id, key, expected, icon: None, before: None, zones: None, replay: None }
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
/// Приложения, которые открываются только настоящим кликом; хранятся в настройках.
static NEEDS_CLICK: Mutex<Option<HashSet<String>>> = Mutex::new(None);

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

/// Итог ожидания окна: открывшееся запоминается за кнопкой `button`, потом решает машина.
fn report_opened(id: u64, button: Button, event: Event) {
    on_main(move |controller| {
        if let Event::Opened { opened, .. } = event {
            controller.learn(id, button, opened);
        }
        controller.dispatch(event);
    });
}

impl Controller {
    /// Пишет снимок машины для фоновых шагов и перехвата. Зовёт только `dispatch`.
    pub(super) fn publish_press(&self, bar: Bar) {
        let press = match bar {
            Bar::Pressing(press) => Some(press),
            _ => None,
        };
        *NOW.lock().unwrap_or_else(PoisonError::into_inner) =
            press.map(|press| Now { id: press.id, phase: press.phase, collapse: press.collapse });
        let view = press.filter(|press| press.phase == (Phase::Open { menu: true, shown: true })).and_then(|press| {
            let work = self.ivars().press.borrow();
            let work = work.as_ref().filter(|work| work.id == press.id)?;
            Some(crate::menu_tap::View { press: press.id, pid: work.icon.as_ref()?.pid, zones: work.zones? })
        });
        crate::menu_tap::set_view(view);
    }

    /// Перехват поймал клик мимо открытого меню нажатия `press` и отправил Esc. `replay` —
    /// клик по другому значку строки: он повторится, когда меню закроется.
    pub(crate) fn menu_tapped(&self, press: u64, anchor: bool, replay: Option<(CGPoint, Button)>) {
        if let Some(work) = self.ivars().press.borrow_mut().as_mut().filter(|work| work.id == press) {
            work.replay = replay;
        }
        self.dispatch(Event::MenuTapped { press, anchor, elsewhere: replay.is_some() });
    }

    /// Запоминает, что открыла кнопка у значка нажатия `press`.
    fn learn(&self, press: u64, button: Button, opened: Opened) {
        let work = self.ivars().press.borrow();
        if let Some(work) = work.as_ref().filter(|work| work.id == press) {
            self.ivars().apps.borrow_mut().learn(&work.key, button, opened);
        }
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
        let app = split_key(&icon.key).map_or(icon.key.clone(), |(app, _)| app.to_string());
        let before = self.before(&icon);
        match effect {
            Effect::PressAx => {
                thread::spawn(move || {
                    agent::press_app_item(icon.pid, index_of(&icon.key));
                    let opened = opened_event(id, &icon, &before, wait_opened(&icon, &before), "через Accessibility");
                    report_opened(id, Button::Left, opened);
                });
            }
            Effect::Click { button, attempt } => {
                match attempt {
                    Attempt::First => {}
                    Attempt::Fallback => {
                        log::debug!("копия: {app} не открылась через Accessibility — дальше настоящим кликом");
                        remember_click_app(app);
                    }
                    Attempt::Retry => log::debug!(
                        "копия: {app} не открылась, а эта кнопка открывала {:?} — приложение было в другом состоянии, кликаю ещё раз",
                        press.expect
                    ),
                }
                thread::spawn(move || {
                    let opened = click_and_wait(&icon, button, &before);
                    report_opened(id, button, opened_event(id, &icon, &before, opened, "настоящим кликом"));
                });
            }
            Effect::Watch => {
                if let Some(work) = self.ivars().press.borrow_mut().as_mut() {
                    work.zones = zones(&icon);
                }
                thread::spawn(move || watch_closed(id, &icon, &before));
            }
            Effect::Close { escaped } => {
                let replay = self.ivars().press.borrow_mut().as_mut().and_then(|work| work.replay.take());
                thread::spawn(move || {
                    let closed = close_opened(&icon, &before, escaped);
                    if let Some((point, button)) = replay {
                        if closed {
                            log::debug!("копия: клик по строке при открытом меню — повторяю его после закрытия");
                            crate::mouse::click_at(point, button);
                        } else {
                            log::warn!("копия: меню не закрылось от Esc — клик по строке не повторяю");
                        }
                    }
                    report(Event::Closed { press: id });
                });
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

    /// Что было у приложения до нажатия: снимается один раз, запасной и повторный клик
    /// сравнивают с тем же.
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

/// Рамки `<`, своего значка и строки для перехвата кликов мимо меню.
fn zones(icon: &IconWindow) -> Option<crate::menu_tap::Zones> {
    let (anchor, bar) = super::anchor_and_bar()?;
    let own = CGRect::new(CGPoint::new(icon.x, bar.origin.y), CGSize::new(icon.width, bar.size.height));
    Some(crate::menu_tap::Zones { anchor, own, bar })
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
        thread::sleep(MENU_POLL);
    }
    None
}

/// Событие по итогу ожидания: что открылось — меню, всплывающее окно или окно приложения.
fn opened_event(id: u64, icon: &IconWindow, before: &Before, opened: Option<Opened>, how: &str) -> Event {
    let Some(opened) = opened else {
        log::debug!("копия: {} не открылась ({})", icon.key, seen(icon, before));
        return Event::NotOpened { press: id };
    };
    let opened = match opened {
        Opened::Window => {
            log::debug!("копия: {} открыла окно приложения {how}", icon.key);
            Opened::Window
        }
        _ => {
            let index = index_of(&icon.key);
            let popup = crate::windows::popup_menus_of(icon.pid).iter().any(|id| !before.menus.contains(id));
            let menu = popup || agent::app_menu_shown(icon.pid, index);
            let what = if menu { "меню" } else { "всплывающее окно" };
            log::debug!("копия: {} открыла {what} {how} ({})", icon.key, seen(icon, before));
            if menu { Opened::Menu } else { Opened::Popover }
        }
    };
    Event::Opened { press: id, opened }
}

/// Настоящий клик и ожидание, что он откроет.
fn click_and_wait(icon: &IconWindow, button: Button, before: &Before) -> Option<Opened> {
    real_click(icon, button).then(|| wait_opened(icon, before)).flatten()
}

/// Настоящий клик по середине иконки: часть приложений открывается только от события мыши.
fn real_click(icon: &IconWindow, button: Button) -> bool {
    let height = agent::bar_height().unwrap_or(0.0);
    let center = CGPoint::new(icon.x + icon.width / 2.0, height / 2.0);
    height > 0.0 && crate::mouse::click_at(center, button)
}

/// Открывается ли приложение только настоящим кликом.
pub(super) fn needs_click(app: &str) -> bool {
    let mut apps = NEEDS_CLICK.lock().unwrap_or_else(PoisonError::into_inner);
    apps.get_or_insert_with(|| crate::settings::click_apps().into_iter().collect()).contains(app)
}

/// Запоминает навсегда, что приложение открывается только настоящим кликом.
fn remember_click_app(app: String) {
    let mut apps = NEEDS_CLICK.lock().unwrap_or_else(PoisonError::into_inner);
    let apps = apps.get_or_insert_with(|| crate::settings::click_apps().into_iter().collect());
    if apps.insert(app) {
        let mut list: Vec<String> = apps.iter().cloned().collect();
        list.sort();
        crate::settings::set_click_apps(&list);
    }
}

/// Что было у приложения до нажатия: меню и всплывающие окна, обычные окна, выделение значка.
#[derive(Clone)]
pub(super) struct Before {
    menus: Vec<u32>,
    windows: Vec<u32>,
    /// Приложение на переднем плане.
    front: i32,
    /// Значок уже был выделен: такое выделение ничего не говорит, у части приложений (Google
    /// Drive) оно не снимается, когда окно закрыто.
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
    format!("новые окна {windows:?}, меню {}, выделен {}→{}", state.menu, before.selected, state.selected)
}

/// Процесс приложения на переднем плане.
fn front_pid() -> i32 {
    objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication().map_or(0, |app| app.processIdentifier())
}

/// Ждёт, пока нажатие что-то откроет: меню или окно у иконки, окно приложения или другое
/// приложение на переднем плане.
fn wait_opened(icon: &IconWindow, before: &Before) -> Option<Opened> {
    let (pid, index) = (icon.pid, index_of(&icon.key));
    let limit = Instant::now() + PRESS_APPEAR_TIMEOUT;
    loop {
        if menu_open(pid, index, before) {
            return Some(Opened::Menu);
        }
        if crate::windows::app_windows_of(pid).iter().any(|id| !before.windows.contains(id)) {
            return Some(Opened::Window);
        }
        // Значок помощника открыл основное приложение: на передний план вышел другой процесс.
        let front = front_pid();
        if front != before.front && front != pid && front != std::process::id() as i32 {
            return Some(Opened::Window);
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

/// Ждёт, пока закроются меню иконки и все всплывающие окна приложения, и сообщает, видно ли
/// меню сейчас. Приложения подменяют окно меню на лету, поэтому следим за всеми, а не за одним
/// номером. Машина ушла с этапа ожидания — шаг молча кончается.
fn watch_closed(id: u64, icon: &IconWindow, before: &Before) {
    let (pid, index) = (icon.pid, index_of(&icon.key));
    let limit = Instant::now() + MENU_MAX_OPEN;
    let (mut quiet, mut shown) = (0, true);
    while quiet < MENU_CLOSED_POLLS && Instant::now() < limit {
        if !open(id) {
            return;
        }
        let now_open = menu_open(pid, index, before);
        if now_open != shown {
            shown = now_open;
            report(Event::MenuSeen { press: id, shown });
        }
        quiet = if now_open { 0 } else { quiet + 1 };
        thread::sleep(MENU_POLL);
    }
    log::debug!("копия: окна приложения закрылись");
    report(Event::Closed { press: id });
}

/// Закрывает то, что открыло нажатие, — по клику по `<`, мимо или перехвату. Клик мимо
/// меню и всплывающие окна закрывает сам: Esc — только если за срок не закрылось, иначе Esc
/// в приложение без окна даёт звук ошибки. Значок, спрятанный с открытым окном, приложение
/// может так и не закрыть у себя (Electron). `escaped` — Esc уже отправил перехват.
/// Ложь — окна не закрылись.
fn close_opened(icon: &IconWindow, before: &Before, escaped: bool) -> bool {
    let (pid, index) = (icon.pid, index_of(&icon.key));
    if escaped {
        return wait_closed(pid, index, before, ESCAPE_CLOSE_TIMEOUT);
    }
    if wait_closed(pid, index, before, SELF_CLOSE_TIMEOUT) {
        log::debug!("копия: окна приложения закрылись сами");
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
