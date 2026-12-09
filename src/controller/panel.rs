//! Панель на macOS 27: три ряда, ограничение видимости, снимки, нажатие копии и редактор.
//!
//! - **Ручной режим.** Строку прячет ограничение видимости: свёрнутой видно только правее `<`,
//!   раскрытой — всё, кроме приложений панели. Копия на время меню разрешает своё приложение,
//!   и оно встаёт вплотную к `<`. Не нажалось через Accessibility — остаётся у `<` до
//!   сворачивания строки, его нажимают самим.
//! - **Авто.** В панели то, что ушло за системную `»`; копия нажимает `»` под шторкой.
//!
//! Мышь Nook не трогает: иконки нажимаются только через Accessibility.
//!   Ограничения нет механизма или Nook не в «Программах» — панель всегда в авто.
//!
//! Чтения и снимки идут в фоне; каждый результат несёт поколение строки и отбрасывается, если
//! строку с тех пор сворачивали или раскрывали.

use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly};
use objc2_app_kit::{NSImage, NSScreen, NSWorkspace};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSBundle, NSNumber, NSSize};

use super::state::{Effect, Event};
use super::{on_main, on_main_wait, Controller};
use crate::agent::{self, IconWindow};
use crate::layout::{self, app_of, Mode, Rows};
use crate::panel::Panel;
use crate::shroud::Shroud;
use crate::status_bar::ANCHOR_AUTOSAVE;
use crate::tuning::{
    BAR_SETTLE, MENU_CLOSED_POLLS, MENU_MAX_OPEN, MENU_POLL, OVERFLOW_SETTLE, PRESS_APPEAR_TIMEOUT, REVEAL_TIMEOUT,
    STRIP_FALLBACK_WIDTH,
};
use crate::visibility;

/// Клик по `<` во время нажатия копии: работа перестаёт ждать окно. Пишет главный поток.
static PRESS_STOP: AtomicBool = AtomicBool::new(false);
/// macOS отказала в ограничении: до перезапуска Nook прячет спейсером.
static REFUSED: AtomicBool = AtomicBool::new(false);
/// Приложения, которые открываются только настоящим кликом; хранятся в настройках.
static NEEDS_CLICK: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Клик по `<` во время нажатия копии: работа перестаёт ждать окно, строка сворачивается.
pub fn stop_press() {
    PRESS_STOP.store(true, Ordering::SeqCst);
}


/// Прячет ли Nook ограничением видимости. macOS сопоставляет список только с приложениями из
/// «Программ»: запущенный из другого места Nook спрятал бы и свой `<`.
pub fn restricts() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    let installed = *INSTALLED.get_or_init(|| NSBundle::mainBundle().bundlePath().to_string().starts_with("/Applications/"));
    !REFUSED.load(Ordering::SeqCst) && installed && visibility::is_available()
}

/// Спейсер нужен, только когда прячет он: при ограничении видимости его в строке нет.
pub fn uses_spacer() -> bool {
    !restricts()
}

/// Приложение, которое не нажалось через Accessibility: стоит у `<`, пока его меню не откроют
/// и не закроют или пока строку не свернут — кликом по `<` или таймером, когда меню закрыто.
pub(super) struct Kept {
    app: String,
    pid: i32,
    /// Номер иконки приложения слева направо.
    index: usize,
    /// Окна приложения, что были до того: они не считаются его меню.
    before: Vec<u32>,
    /// Меню уже открывали.
    opened: bool,
}

impl Kept {
    fn menu_open(&self) -> bool {
        menu_open(self.pid, self.index, &self.before)
    }
}

/// Номера окон шторок: снимки их исключают.
type ShroudIds = [u32; 2];

/// Снимок иконки: ключ, ширина и картинка.
type Shot = (String, NSSize, CFRetained<CGImage>);

impl Controller {
    fn mode(&self) -> Mode {
        if crate::settings::automatic_layout() || !restricts() { Mode::Auto } else { Mode::Manual }
    }

    /// Новое поколение строки: прежние фоновые чтения больше не применяются.
    fn next_epoch(&self) -> u64 {
        let epoch = self.ivars().epoch.get() + 1;
        self.ivars().epoch.set(epoch);
        epoch
    }

    fn is_current(&self, epoch: u64) -> bool {
        self.ivars().epoch.get() == epoch && !self.collapsed()
    }

    fn shroud_ids(&self) -> ShroudIds {
        let id = |shroud: &std::cell::RefCell<Option<Shroud>>| shroud.borrow().as_ref().map_or(0, Shroud::window_id);
        [id(&self.ivars().shroud), id(&self.ivars().spill)]
    }

    /// Создаёт шторки и панель. Зовётся при запуске.
    pub(super) fn setup_panel(&self) {
        let mtm = self.mtm();
        *self.ivars().shroud.borrow_mut() = Some(Shroud::new(mtm));
        *self.ivars().spill.borrow_mut() = Some(Shroud::new(mtm));
        *self.ivars().panel.borrow_mut() = Some(Panel::new(mtm));
    }

    /// Держит ограничение по состоянию строки. Пока идёт нажатие копии, список держит оно.
    pub(super) fn apply_restriction(&self) {
        if !restricts() || self.busy() {
            return;
        }
        let collapsed = self.collapsed();
        if collapsed {
            self.ivars().kept.take();
            self.ivars().grown.borrow_mut().clear();
        }
        let sections = self.ivars().sections.borrow();
        let allowed = match self.ivars().kept.borrow().as_ref() {
            Some(kept) => Some(layout::revealed(&sections, &kept.app)),
            None if collapsed => layout::allowed(true, self.mode(), &sections, &[]),
            None => layout::allowed(false, self.mode(), &sections, &running_bundles()).map(|list| {
                let grown = layout::grown(&self.ivars().grown.borrow(), list, &sections.panel);
                *self.ivars().grown.borrow_mut() = grown.clone();
                grown
            }),
        };
        drop(sections);
        match allowed {
            Some(list) => visibility::hold(list, |ok| {
                if !ok {
                    on_main(|controller| controller.restriction_refused());
                }
            }),
            None => visibility::release(),
        }
    }

    /// macOS отказала в ограничении: Nook дальше прячет спейсером, панель — в авто.
    fn restriction_refused(&self) {
        if REFUSED.swap(true, Ordering::SeqCst) {
            return;
        }
        log::error!("ограничение видимости недоступно: прячу спейсером");
        visibility::release();
        if let Some(items) = self.items() {
            items.spacer.setVisible(true);
            if self.collapsed() {
                items.spacer.setLength(self.hidden_width());
            }
        }
    }

    /// Сводит чтение строки с прошлой картиной и делит её на ряды.
    fn take_reading(&self, read: &[IconWindow]) {
        let wanted = visibility::wanted();
        let shown = |app: &str| wanted.as_ref().is_none_or(|list| list.iter().any(|allowed| allowed == app));
        let running = running_bundles();
        let is_running = |app: &str| running.iter().any(|known| known == app);
        let icons = layout::merge(&self.ivars().icons.borrow(), read, shown, is_running);
        *self.ivars().icons.borrow_mut() = icons;
        self.divide();
    }

    /// Ряды по текущей картине строки и списку панели из настроек.
    fn divide(&self) {
        let icons = self.ivars().icons.borrow();
        let Some(anchor) = icons.iter().find(|icon| icon.name == ANCHOR_AUTOSAVE) else { return };
        let sections = layout::sections(&icons, anchor.x, &crate::settings::panel_apps());
        drop(icons);
        *self.ivars().sections.borrow_mut() = sections;
    }

    /// Строка раскрылась: ограничение по раскрытой строке, затем чтение.
    pub(super) fn panel_after_expand(&self) {
        let epoch = self.next_epoch();
        let reshoot = std::mem::take(&mut *self.ivars().reshoot.borrow_mut());
        self.ivars().shot_apps.borrow_mut().retain(|app| !reshoot.contains(app));
        self.apply_restriction();
        // Готовые картинки показываются сразу, чтение строки только обновит панель.
        self.render_panel();
        self.read_panel(epoch, true);
    }

    /// Строка сворачивается: панель прячется, ряды берутся из чтения `icons`, сделанного при
    /// сворачивании, ограничение по свёрнутой строке.
    pub(super) fn panel_before_collapse(&self, icons: &[IconWindow]) {
        self.next_epoch();
        self.ivars().calm.borrow_mut().clear();
        if let Some(panel) = self.ivars().panel.borrow_mut().as_mut() {
            panel.hide();
        }
        if restricts() {
            self.take_reading(icons);
            self.apply_restriction();
        }
    }

    /// Тик сторожа, пока строка раскрыта: прочитать строку, если не идёт нажатие или чтение.
    pub(super) fn tick_read(&self) {
        if self.busy() || self.ivars().reading.get() {
            return;
        }
        self.follow_kept();
        self.read_panel(self.ivars().epoch.get(), false);
    }

    /// Читает строку в фоне и снимает нарисованные иконки левее `<` без картинки. `settle` —
    /// строка только что раскрылась, сначала дать ей встать.
    fn read_panel(&self, epoch: u64, settle: bool) {
        if self.ivars().reading.replace(true) {
            // Идущее чтение начато до нового раскрытия и будет выброшено: нужно новое.
            if settle {
                self.ivars().reread.set(true);
            }
            return;
        }
        let mode = self.mode();
        let known: Vec<(String, f64)> = self.ivars().pictures.borrow().iter().map(|(key, (_, width))| (key.clone(), *width)).collect();
        let ids = self.shroud_ids();
        // Проявленное у `<` приложение подсвечено или открыто: снимок взял бы подсветку.
        let shoot = self.ivars().kept.borrow().is_none();
        // Приложения панели снимает только проход снимков: в обычном чтении они видны лишь
        // на ходу — их тащат, прячут или проявляют.
        let panel_apps = if mode == Mode::Manual { crate::settings::panel_apps() } else { Vec::new() };
        // Иконка, что только встала на место, ещё может долетать после переноса или появления.
        let calm = self.ivars().calm.borrow().clone();
        thread::spawn(move || {
            if settle {
                thread::sleep(BAR_SETTLE);
            }
            let icons = agent::icon_layout();
            let anchor = icons.iter().find(|icon| icon.name == ANCHOR_AUTOSAVE).map_or(f64::MAX, |anchor| anchor.x);
            let missing: Vec<IconWindow> = icons
                .iter()
                .filter(|icon| icon.onscreen && icon.x < anchor)
                .filter(|icon| app_of(icon).is_some_and(|app| !panel_apps.iter().any(|panel| panel == app)))
                .filter(|icon| !known.iter().any(|(key, width)| *key == icon.key && *width == icon.width))
                .filter(|icon| calm.iter().any(|(key, x, width)| *key == icon.key && *x == icon.x && *width == icon.width))
                .cloned()
                .collect();
            let missing = if shoot { missing } else { Vec::new() };
            let shots = still_shots(shoot_icons(&missing, &ids), &missing);
            let mut hidden = Vec::new();
            if shoot && mode == Mode::Auto {
                hidden = icons
                    .iter()
                    .filter(|icon| app_of(icon).is_some() && !icon.onscreen && icon.x < anchor)
                    .filter(|icon| !known.iter().any(|(key, _)| *key == icon.key))
                    .map(|icon| icon.key.clone())
                    .collect();
            }
            on_main(move |controller| {
                // Отклонённое чтение устарело: его иконки за `»` снимать нельзя.
                if controller.apply_reading(epoch, icons, shots) && !hidden.is_empty() {
                    controller.shoot_behind(hidden);
                }
            });
        });
    }

    /// Новое чтение строки: вердикт сторожа, картинки, ряды, ограничение, вид панели и
    /// редактора. При нарушенном порядке ряды не трогаются. Ложь — чтение не применено.
    fn apply_reading(&self, epoch: u64, icons: Vec<IconWindow>, shots: Vec<Shot>) -> bool {
        self.ivars().reading.set(false);
        if self.ivars().reread.replace(false) && !self.collapsed() {
            self.read_panel(self.ivars().epoch.get(), true);
        }
        if !self.is_current(epoch) {
            return false;
        }
        *self.ivars().calm.borrow_mut() =
            icons.iter().filter(|icon| icon.onscreen).map(|icon| (icon.key.clone(), icon.x, icon.width)).collect();
        let windows = crate::bar::BarWindows::from(icons);
        if self.judge_order(&windows) != crate::bar::Order::Ok {
            return false;
        }
        let icons = windows.icons().to_vec();
        self.keep_shots(shots);
        if self.busy() {
            return false;
        }
        self.take_reading(&icons);
        self.apply_restriction();
        self.render_panel();
        self.render_editor();
        self.shoot_panel_if_needed();
        true
    }

    fn keep_shots(&self, shots: Vec<Shot>) {
        let mut pictures = self.ivars().pictures.borrow_mut();
        for (key, size, image) in shots {
            match crate::mask::icon(&image, size) {
                Some(mask) => {
                    log::debug!("панель: снимок {key} {}×{} принят", size.width, size.height);
                    pictures.insert(key, (mask, size.width));
                }
                None => log::debug!("панель: снимок {key} в брак"),
            }
        }
    }

    /// Ряды для панели и редактора: иконки панели в её порядке, основной ряд — в порядке строки.
    fn rows(&self) -> Rows {
        let icons = self.ivars().icons.borrow();
        if self.mode() == Mode::Auto {
            return layout::overflow_rows(&icons);
        }
        let sections = self.ivars().sections.borrow();
        let of = |apps: &[String]| -> Vec<IconWindow> {
            apps.iter()
                .flat_map(|app| icons.iter().filter(move |icon| app_of(icon) == Some(app.as_str())))
                .cloned()
                .collect()
        };
        let mut main = of(&sections.main);
        main.sort_by(|a, b| a.x.total_cmp(&b.x));
        Rows { panel: of(&sections.panel), main }
    }

    /// Номер иконки для панели и редактора: место ключа в реестре сессии.
    fn id_of(&self, key: &str) -> u32 {
        let mut keys = self.ivars().keys.borrow_mut();
        let index = keys.iter().position(|known| known == key).unwrap_or_else(|| {
            keys.push(key.to_owned());
            keys.len() - 1
        });
        index as u32
    }

    fn key_of(&self, id: u32) -> Option<String> {
        self.ivars().keys.borrow().get(id as usize).cloned()
    }

    /// Картинки иконок `icons` в их порядке, у которых есть снимок.
    fn pictures_of(&self, icons: &[IconWindow]) -> (Vec<u32>, Vec<Retained<NSImage>>) {
        let pictures = self.ivars().pictures.borrow();
        icons
            .iter()
            .filter_map(|icon| pictures.get(&icon.key).map(|(image, _)| (icon.key.clone(), image.clone())))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(key, image)| (self.id_of(&key), image))
            .unzip()
    }

    /// Панель под строкой: копии иконок панели, пока строка раскрыта и у `<` не стоит
    /// проявленное приложение.
    fn render_panel(&self) {
        let rows = self.rows();
        let (ids, images) = self.pictures_of(&rows.panel);
        let target: &AnyObject = self.as_ref();
        let mtm = self.mtm();
        let anchor_window = self.items().and_then(|items| items.anchor.button(mtm)).and_then(|button| button.window());
        let mut panel = self.ivars().panel.borrow_mut();
        let Some(panel) = panel.as_mut() else { return };
        let revealing = self.busy() || self.ivars().kept.borrow().is_some();
        if !crate::settings::show_panel() || ids.is_empty() || self.collapsed() || revealing {
            panel.hide();
            return;
        }
        let numbers: Vec<Retained<NSNumber>> = ids.iter().map(|id| NSNumber::new_u32(*id)).collect();
        panel.set_order(mtm, target, &ids);
        panel.set_icons(mtm, target, &NSArray::from_retained_slice(&images), &NSArray::from_retained_slice(&numbers));
        if let Some(window) = anchor_window {
            panel.show_below(&window);
        }
    }

    fn hide_panel(&self) {
        if let Some(panel) = self.ivars().panel.borrow_mut().as_mut() {
            panel.hide();
        }
    }

    /// Редактор в настройках: панель и основной ряд.
    fn render_editor(&self) {
        let settings = self.ivars().settings.borrow();
        let Some(settings) = settings.as_ref().filter(|settings| settings.is_layout_shown()) else { return };
        if settings.editor.is_dragging() {
            return;
        }
        let rows = self.rows();
        let (panel_ids, panel_images) = self.pictures_of(&rows.panel);
        let (main_ids, main_images) = self.pictures_of(&rows.main);
        let ids: Vec<Retained<NSNumber>> = panel_ids.iter().chain(&main_ids).map(|id| NSNumber::new_u32(*id)).collect();
        let images: Vec<Retained<NSImage>> = panel_images.into_iter().chain(main_images).collect();
        settings.editor.set_icons(
            &NSArray::from_retained_slice(&images),
            &NSArray::from_retained_slice(&ids),
            &panel_ids,
            &main_ids,
        );
    }

    /// Раздел «Расположение» открыт: строка раскрывается, чтобы снять основной ряд.
    pub(super) fn editor_needs_icons(&self) {
        if self.collapsed() {
            self.expand();
        } else {
            self.render_editor();
            self.tick_read();
        }
    }

    /// Клик по копии `id` в панели: нажать настоящую иконку.
    pub(super) fn clone_clicked(&self, id: u32) {
        let Some(key) = self.key_of(id) else { return };
        let reveal = self.mode() == Mode::Manual;
        if self.dispatch(Event::CloneClick { reveal }) != Effect::StartPress {
            log::debug!("копия: {key} — строка занята, клик пропущен");
            return;
        }
        PRESS_STOP.store(false, Ordering::SeqCst);
        let (ids, height) = (self.shroud_ids(), self.bar_height());
        if !reveal {
            thread::spawn(move || {
                press(&key, &ids, height);
                on_main(|controller| controller.press_done(None));
            });
            return;
        }
        let Some(app) = key.split_once('#').map(|(app, _)| app.to_string()) else {
            self.press_done(None);
            return;
        };
        self.hide_panel();
        let list = layout::revealed(&self.ivars().sections.borrow(), &app);
        log::debug!("копия: проявляю {app}");
        visibility::hold(list, move |ok| {
            if !ok {
                on_main(|controller| {
                    controller.restriction_refused();
                    controller.press_done(None);
                });
                return;
            }
            thread::spawn(move || {
                let kept = press_revealed(&key);
                on_main(move |controller| controller.press_done(kept));
            });
        });
    }

    /// Нажатие закончилось. Не нажатое приложение `kept` остаётся у `<`, если свернуть не
    /// просили; иначе проявленное приложение уходит вместе со сворачиванием.
    fn press_done(&self, kept: Option<Kept>) {
        // Новое нажатие отменяет прежнее приложение у `<`: держится только то, что не нажалось сейчас.
        let keep = self.dispatch(Event::PressDone { kept: kept.is_some() }) == Effect::Keep;
        *self.ivars().kept.borrow_mut() = if keep { kept } else { None };
        if !self.collapsed() {
            self.apply_restriction();
            self.render_panel();
        }
    }

    /// У приложения, оставленного у `<`, открыто меню: строку не сворачивать.
    pub(super) fn kept_menu_open(&self) -> bool {
        self.ivars().kept.borrow().as_ref().is_some_and(Kept::menu_open)
    }

    /// Тик: меню приложения, оставленного у `<`, открыли и закрыли — оно прячется.
    fn follow_kept(&self) {
        let closed = match self.ivars().kept.borrow_mut().as_mut() {
            Some(kept) if kept.menu_open() => {
                kept.opened = true;
                false
            }
            Some(kept) => kept.opened,
            None => false,
        };
        if closed {
            self.ivars().kept.take();
            self.dispatch(Event::KeptClosed);
            if !self.collapsed() {
                self.apply_restriction();
                self.render_panel();
            }
        }
    }

    /// Авто: иконки за `»` без снимка — на миг выводятся и снимаются.
    fn shoot_behind(&self, hidden: Vec<String>) {
        if self.dispatch(Event::ShootStart) != Effect::StartShoot {
            return;
        }
        let (ids, height) = (self.shroud_ids(), self.bar_height());
        thread::spawn(move || {
            let shots = shoot_behind_overflow(&hidden, height, &ids);
            on_main(move |controller| {
                controller.keep_shots(shots);
                controller.dispatch(Event::ShootDone);
                controller.render_panel();
                controller.render_editor();
            });
        });
    }

    /// Иконке панели нет снимка или её ещё не видели: приложения панели на миг проявляются
    /// под шторкой и снимаются. Каждое приложение — не больше одного прохода за запуск.
    fn shoot_panel_if_needed(&self) {
        if self.mode() != Mode::Manual || self.collapsed() || !crate::permissions::screen_recording_granted() {
            return;
        }
        let rows = self.rows();
        let pictures = self.ivars().pictures.borrow();
        let seen: Vec<&str> = rows.panel.iter().filter_map(app_of).collect();
        let running = running_bundles();
        let lacking: Vec<String> = crate::settings::panel_apps()
            .into_iter()
            .filter(|app| running.contains(app))
            .filter(|app| {
                !seen.contains(&app.as_str())
                    || rows.panel.iter().any(|icon| app_of(icon) == Some(app.as_str()) && !pictures.contains_key(&icon.key))
            })
            .filter(|app| !self.ivars().shot_apps.borrow().contains(app))
            .collect();
        drop(pictures);
        if lacking.is_empty() || self.dispatch(Event::ShootStart) != Effect::StartShoot {
            return;
        }
        self.ivars().shot_apps.borrow_mut().extend(lacking.iter().cloned());
        let strip = self.panel_strip();
        let (ids, epoch) = (self.shroud_ids(), self.ivars().epoch.get());
        log::debug!("панель: проход снимков {lacking:?}");
        thread::spawn(move || {
            let cover = strip.and_then(|rect| crate::capture::screen_rect(rect, &ids).map(|image| (image, rect)));
            on_main_wait(move |controller| {
                if let (Some((image, rect)), Some(shroud)) = (&cover, controller.ivars().shroud.borrow_mut().as_mut()) {
                    shroud.show(controller.mtm(), image, *rect);
                }
                visibility::release();
            });
            thread::sleep(BAR_SETTLE);
            let icons = agent::icon_layout();
            let shown: Vec<IconWindow> = icons
                .iter()
                .filter(|icon| icon.onscreen && app_of(icon).is_some_and(|app| lacking.iter().any(|wanted| wanted == app)))
                .cloned()
                .collect();
            let shots = still_shots(shoot_icons(&shown, &ids), &shown);
            // Иконка была, но сдвинулась во время снимка: приложение снимется при следующем
            // раскрытии. Приложение без иконки в строке больше не снимается.
            let moved: Vec<String> = shown
                .iter()
                .filter(|icon| !shots.iter().any(|(key, ..)| *key == icon.key))
                .filter_map(|icon| app_of(icon).map(str::to_string))
                .collect();
            on_main(move |controller| {
                controller.ivars().reshoot.borrow_mut().extend(moved);
                controller.keep_shots(shots);
                controller.dispatch(Event::ShootDone);
                if controller.is_current(epoch) {
                    controller.take_reading(&icons);
                }
                controller.apply_restriction();
                controller.render_panel();
                controller.render_editor();
            });
            thread::sleep(BAR_SETTLE);
            on_main(|controller| {
                if let Some(shroud) = controller.ivars().shroud.borrow_mut().as_mut() {
                    shroud.hide();
                }
            });
        });
    }

    /// Полоса, где встают приложения панели, когда ограничение снято: от чёлки (или меню
    /// активного приложения) до основного ряда.
    fn panel_strip(&self) -> Option<CGRect> {
        let icons = self.ivars().icons.borrow();
        let sections = self.ivars().sections.borrow();
        let right = icons
            .iter()
            .find(|icon| app_of(icon).is_some_and(|app| sections.main.iter().any(|main| main == app)))
            .or_else(|| icons.iter().find(|icon| icon.name == ANCHOR_AUTOSAVE))?
            .x;
        let left = self.notch_edge().or_else(agent::app_menu_right).unwrap_or(right - STRIP_FALLBACK_WIDTH).max(0.0);
        (right > left).then(|| CGRect::new(CGPoint::new(left, 0.0), CGSize::new(right - left, self.bar_height())))
    }

    /// Плитку бросили в редакторе: меняется список приложений панели, строка следует за ним.
    pub(super) fn tile_dropped(&self) {
        if self.mode() != Mode::Manual {
            self.render_editor();
            return;
        }
        let order = self.ivars().settings.borrow().as_ref().map(|settings| settings.editor.order());
        let Some((panel_ids, _)) = order else { return };
        let mut dropped: Vec<String> = Vec::new();
        for key in panel_ids.iter().filter_map(|id| self.key_of(*id)) {
            if let Some((app, _)) = key.split_once('#') {
                dropped.push(app.to_string());
            }
        }
        let present: Vec<String> = self.ivars().icons.borrow().iter().filter_map(app_of).map(str::to_string).collect();
        let panel = layout::edited_panel(&crate::settings::panel_apps(), &dropped, &present);
        log::info!("редактор: панель {panel:?}");
        crate::settings::set_panel_apps(&panel);
        self.divide();
        self.apply_restriction();
        self.render_panel();
        self.render_editor();
    }

    /// Вторая шторка над левой частью строки на время нажатия `»`.
    fn show_spill(&self, image: &CGImage, rect: CGRect) {
        if let Some(spill) = self.ivars().spill.borrow_mut().as_mut() {
            spill.show(self.mtm(), image, rect);
        }
    }

    fn hide_spill(&self) {
        if let Some(spill) = self.ivars().spill.borrow_mut().as_mut() {
            spill.hide();
        }
    }

    /// Переключатель «Автоматически»: ограничение и ряды по новому режиму.
    pub(super) fn automatic_switched(&self, on: bool) {
        crate::settings::set_automatic_layout(on);
        if let Some(settings) = self.ivars().settings.borrow().as_ref() {
            settings.refresh();
        }
        if !self.collapsed() {
            self.panel_after_expand();
        }
    }

    /// Переключатель «Показывать панель».
    pub(super) fn show_panel_switched(&self, on: bool) {
        crate::settings::set_show_panel(on);
        self.render_panel();
        if let Some(settings) = self.ivars().settings.borrow().as_ref() {
            settings.refresh();
        }
    }

    /// Мышь над панелью — для автосворачивания это как мышь на строке.
    pub(super) fn mouse_on_panel(&self) -> bool {
        self.ivars().panel.borrow().as_ref().is_some_and(Panel::contains_mouse)
    }

    /// Высота строки меню: окна MenuBarAgent, иначе основного экрана.
    pub(super) fn bar_height(&self) -> f64 {
        agent::bar_height().unwrap_or_else(|| {
            NSScreen::screens(self.mtm())
                .firstObject()
                .map(|screen| {
                    let (frame, visible) = (screen.frame(), screen.visibleFrame());
                    frame.origin.y + frame.size.height - (visible.origin.y + visible.size.height)
                })
                .filter(|height| *height > 0.0)
                .unwrap_or_else(|| objc2_app_kit::NSStatusBar::systemStatusBar().thickness())
        })
    }
}

/// Bundle id запущенных приложений, по алфавиту: тот же набор — тот же список ограничения.
fn running_bundles() -> Vec<String> {
    let mut bundles: Vec<String> = NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter_map(|app| app.bundleIdentifier().map(|bundle| bundle.to_string()))
        .collect();
    bundles.sort();
    bundles.dedup();
    bundles
}

/// Кнопка мыши нажата: иконку могут тащить, а её место в Accessibility прежнее.
fn mouse_pressed() -> bool {
    objc2_app_kit::NSEvent::pressedMouseButtons() != 0
}

/// Снимки иконок `icons` одним снимком полосы высотой строки, как её рисует MenuBarAgent.
/// Пока нажата мышь или высота не прочиталась — ничего: другая высота захватит край под строкой.
fn shoot_icons(icons: &[IconWindow], ids: &ShroudIds) -> Vec<Shot> {
    if icons.is_empty() || !crate::permissions::screen_recording_granted() || mouse_pressed() {
        return Vec::new();
    }
    let Some(height) = agent::bar_height() else {
        log::debug!("панель: высота строки не прочиталась — снимок позже");
        return Vec::new();
    };
    let left = icons.iter().map(|icon| icon.x).fold(f64::MAX, f64::min);
    let right = icons.iter().map(|icon| icon.x + icon.width).fold(f64::MIN, f64::max);
    let rect = CGRect::new(CGPoint::new(left, 0.0), CGSize::new(right - left, height));
    let Some(strip) = crate::capture::screen_rect(rect, ids) else { return Vec::new() };
    for icon in icons {
        log::debug!("панель: снимаю {} x={} w={}", icon.key, icon.x, icon.width);
    }
    let scale = CGImage::width(Some(&strip)) as f64 / rect.size.width;
    icons
        .iter()
        .filter_map(|icon| {
            let part = CGRect::new(
                CGPoint::new(((icon.x - left) * scale).round(), 0.0),
                CGSize::new((icon.width * scale).round(), (height * scale).round()),
            );
            let image = CGImage::with_image_in_rect(Some(&strip), part)?;
            Some((icon.key.clone(), NSSize::new(icon.width, height), image))
        })
        .collect()
}

/// Нажимает проявленную у `<` иконку `key` через Accessibility, как только она нарисовалась,
/// и ждёт, пока закроются её меню. Нажать не вышло — отдаёт приложение: оно остаётся у `<`.
fn press_revealed(key: &str) -> Option<Kept> {
    let Some(icon) = wait_revealed(key) else {
        log::warn!("копия: {key} не проявилась");
        return None;
    };
    if press_and_wait(&icon) {
        return None;
    }
    log::debug!("копия: {key} не нажалась — оставляю у `<`");
    let before = crate::windows::menu_windows_of(icon.pid);
    app_of(&icon).map(|app| Kept { app: app.to_string(), pid: icon.pid, index: index_of(&icon.key), before, opened: false })
}

/// Ждёт, пока иконка `key` нарисуется и встанет.
/// Нарисованная, но ещё доезжающая иконка не годится: клик ушёл бы мимо. Годится та, что два
/// чтения подряд стоит на одном месте.
fn wait_revealed(key: &str) -> Option<IconWindow> {
    let limit = Instant::now() + REVEAL_TIMEOUT;
    let mut previous: Option<IconWindow> = None;
    while Instant::now() < limit && !PRESS_STOP.load(Ordering::SeqCst) {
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

/// Снимки только тех иконок, что за время снимка не сдвинулись и не тащились мышью: снятая
/// на ходу иконка вырезается криво.
fn still_shots(shots: Vec<Shot>, shown: &[IconWindow]) -> Vec<Shot> {
    if !shots.is_empty() && mouse_pressed() {
        log::debug!("панель: мышь нажата во время снимка — в брак");
        return Vec::new();
    }
    let after = agent::icon_layout();
    let moved = |key: &str| {
        let place = |icons: &[IconWindow]| icons.iter().find(|icon| icon.key == key).map(|icon| (icon.x, icon.width));
        place(shown).is_none() || place(shown) != place(&after)
    };
    for (key, ..) in shots.iter().filter(|(key, ..)| moved(key)) {
        log::debug!("панель: снимок {key} сдвинулся — в брак");
    }
    shots.into_iter().filter(|(key, ..)| !moved(key)).collect()
}

/// Нажимает настоящую иконку с ключом `key` и ждёт, пока закроется её окно. Путь авто: иконка
/// за `»` сначала выходит нажатием `»`.
fn press(key: &str, ids: &ShroudIds, height: f64) {
    let icons = agent::icon_layout();
    let Some(icon) = icons.iter().find(|icon| icon.key == key).cloned() else {
        log::warn!("копия: иконки {key} в строке нет");
        return;
    };
    if icon.onscreen {
        press_and_wait(&icon);
        return;
    }
    let done = behind_overflow(ids, height, |icons| {
        match icons.iter().find(|icon| icon.key == key).filter(|icon| icon.onscreen) {
            Some(icon) => {
                press_and_wait(icon);
            }
            None => log::warn!("копия: {key} не вышла из-за `»`"),
        }
    });
    if done.is_none() {
        log::warn!("копия: {key} не нарисована, а `»` нет");
    }
}

/// Снимает иконки панели `keys`, спрятанные за `»`.
fn shoot_behind_overflow(keys: &[String], height: f64, ids: &ShroudIds) -> Vec<Shot> {
    behind_overflow(ids, height, |icons| {
        let shown: Vec<IconWindow> =
            icons.iter().filter(|icon| icon.onscreen && keys.contains(&icon.key)).cloned().collect();
        log::debug!("панель: снимаю из-за `»` {}", shown.len());
        still_shots(shoot_icons(&shown, ids), &shown)
    })
    .unwrap_or_default()
}

/// Выводит иконки из-за `»` под второй шторкой, отдаёт `work` строку с ними и прячет обратно.
/// `»` нет или она уже нажата — `None`.
fn behind_overflow<T>(ids: &ShroudIds, height: f64, work: impl FnOnce(&[IconWindow]) -> T) -> Option<T> {
    let Some((overflow, false)) = agent::overflow() else { return None };
    let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(overflow.origin.x, height));
    if let Some(image) = crate::capture::screen_rect(rect, ids) {
        on_main_wait(move |controller| controller.show_spill(&image, rect));
    }
    agent::press_overflow();
    thread::sleep(OVERFLOW_SETTLE);
    let result = work(&agent::icon_layout());
    if agent::overflow().is_some_and(|(_, expanded)| expanded) {
        agent::press_overflow();
    }
    thread::sleep(OVERFLOW_SETTLE);
    on_main(|controller| controller.hide_spill());
    Some(result)
}

/// Нажимает нарисованную иконку и ждёт, пока закроются меню приложения. Сначала через
/// Accessibility; не открылось — настоящим кликом. Ложь — не открылось ничего.
fn press_and_wait(icon: &IconWindow) -> bool {
    // Пока иконка проявлялась, пользователь кликнул `<`: нажимать уже нельзя.
    if PRESS_STOP.load(Ordering::SeqCst) {
        log::debug!("копия: {} — клик по `<`, не нажимаю", icon.key);
        return false;
    }
    let index = index_of(&icon.key);
    let before = Before {
        menus: crate::windows::menu_windows_of(icon.pid),
        windows: crate::windows::app_windows_of(icon.pid),
        front: front_pid(),
    };
    let app = icon.key.rsplit_once('#').map_or(icon.key.as_str(), |(app, _)| app).to_string();
    // Одно нажатие — один способ: известному приложению сразу настоящий клик, остальным —
    // Accessibility с полным ожиданием, чтобы медленное меню не получило второго клика.
    let by_click = needs_click(&app);
    // Ответ Accessibility ненадёжен: приложение с открытым меню отвечает с опозданием и
    // ошибкой. Открылось ли — решает только ожидание окна, иначе второй клик закроет меню.
    let pressed = by_click && real_click(icon) || !by_click && {
        agent::press_app_item(icon.pid, index);
        true
    };
    let mut opened = pressed.then(|| wait_opened(icon.pid, index, &before, PRESS_APPEAR_TIMEOUT)).flatten();
    let mut by_click = by_click;
    if opened.is_none() && !by_click && !PRESS_STOP.load(Ordering::SeqCst) {
        // Accessibility не открыло ничего за полное время: приложение ждёт события мыши.
        opened = real_click(icon).then(|| wait_opened(icon.pid, index, &before, PRESS_APPEAR_TIMEOUT)).flatten();
        if opened.is_some() {
            by_click = true;
            remember_click_app(app);
        }
    }
    let Some(opened) = opened else {
        log::debug!("копия: {} не открылась (окна до нажатия {:?})", icon.key, before.menus);
        return false;
    };
    let how = if by_click { "настоящим кликом" } else { "через Accessibility" };
    match opened {
        Opened::Menu => {
            let popup = crate::windows::popup_menus_of(icon.pid).iter().any(|id| !before.menus.contains(id));
            let kind = if popup || agent::app_menu_shown(icon.pid, index) { "меню" } else { "всплывающее окно" };
            log::debug!("копия: {} открыла {kind} {how}", icon.key);
            wait_menus_closed(icon.pid, index, &before.menus);
        }
        Opened::Window => log::debug!("копия: {} открыла окно приложения {how}", icon.key),
    }
    true
}

/// Открывается ли приложение только настоящим кликом.
fn needs_click(app: &str) -> bool {
    let mut apps = NEEDS_CLICK.lock().unwrap_or_else(|e| e.into_inner());
    apps.get_or_insert_with(|| crate::settings::click_apps().into_iter().collect()).contains(app)
}

/// Запоминает навсегда, что приложение открывается только настоящим кликом.
fn remember_click_app(app: String) {
    let mut apps = NEEDS_CLICK.lock().unwrap_or_else(|e| e.into_inner());
    let apps = apps.get_or_insert_with(|| crate::settings::click_apps().into_iter().collect());
    if apps.insert(app) {
        let mut list: Vec<String> = apps.iter().cloned().collect();
        list.sort();
        crate::settings::set_click_apps(&list);
    }
}

/// Окна приложения до нажатия: меню и всплывающие окна, обычные окна.
struct Before {
    menus: Vec<u32>,
    windows: Vec<u32>,
    /// Приложение на переднем плане.
    front: i32,
}

/// Процесс приложения на переднем плане.
fn front_pid() -> i32 {
    objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication().map_or(0, |app| app.processIdentifier())
}

/// Что открыло нажатие: меню или всплывающее окно у иконки — или обычное окно приложения.
enum Opened {
    Menu,
    Window,
}

/// Ждёт до `timeout`, пока нажатие что-то откроет.
fn wait_opened(pid: i32, index: usize, before: &Before, timeout: std::time::Duration) -> Option<Opened> {
    let limit = Instant::now() + timeout;
    loop {
        if menu_open(pid, index, &before.menus) {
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

/// Настоящий клик по середине иконки: часть приложений открывается только от события мыши.
fn real_click(icon: &IconWindow) -> bool {
    let height = agent::bar_height().unwrap_or(0.0);
    let center = CGPoint::new(icon.x + icon.width / 2.0, height / 2.0);
    height > 0.0 && crate::mouse::click_at(center)
}

/// Номер иконки приложения из её ключа `app#номер`.
fn index_of(key: &str) -> usize {
    key.rsplit_once('#').and_then(|(_, index)| index.parse().ok()).unwrap_or(0)
}

/// Открыто ли что-то у иконки `index` приложения `pid`: её меню по Accessibility или новое
/// всплывающее окно приложения, которого не было в `before`.
fn menu_open(pid: i32, index: usize, before: &[u32]) -> bool {
    agent::app_item_open(pid, index) || crate::windows::menu_windows_of(pid).iter().any(|id| !before.contains(id))
}

/// Ждёт, пока закроются меню иконки и все всплывающие окна приложения. Приложения подменяют
/// окно меню на лету, поэтому следим за всеми, а не за одним номером.
/// Клик по `<` прекращает ожидание: строка сворачивается, окно приложения Nook не трогает.
fn wait_menus_closed(pid: i32, index: usize, before: &[u32]) {
    let limit = Instant::now() + MENU_MAX_OPEN;
    let mut quiet = 0;
    while quiet < MENU_CLOSED_POLLS && Instant::now() < limit {
        if PRESS_STOP.load(Ordering::SeqCst) {
            // Меню закрывается от клика по `<` само, всплывающее окно — нет: его закрывает Esc.
            if crate::windows::popovers_of(pid).iter().any(|id| !before.contains(id)) {
                log::debug!("копия: клик по `<` — закрываю всплывающее окно клавишей Esc");
                crate::mouse::escape_to(pid);
            } else {
                log::debug!("копия: клик по `<` — не жду окно");
            }
            return;
        }
        quiet = if menu_open(pid, index, before) { 0 } else { quiet + 1 };
        thread::sleep(MENU_POLL);
    }
    log::debug!("копия: окна приложения закрылись");
}
