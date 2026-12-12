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
use crate::mouse::Button;
use crate::panel::Panel;
use crate::shroud::Shroud;
use crate::status_bar::ANCHOR_AUTOSAVE;
use crate::tuning::{
    BAR_SETTLE, MENU_CLOSED_POLLS, MENU_MAX_OPEN, ESCAPE_CLOSE_TIMEOUT, SELF_CLOSE_TIMEOUT, MENU_POLL, BEHIND_RETRY, OVERFLOW_SETTLE, PANEL_CHECK_DELAY, PRESS_APPEAR_TIMEOUT, REVEAL_TIMEOUT,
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
            // Свёрнуто — только правее `<`.
            None if collapsed => Some(sections.visible.clone()),
            None => self.expanded_allowed(),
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

    /// Список раскрытой строки: все запущенные, кроме известных реестру приложений панели.
    /// `None` — прятать нечего, ограничение снимается. Список только растёт, пока строка раскрыта.
    fn expanded_allowed(&self) -> Option<Vec<String>> {
        if self.mode() != Mode::Manual {
            return None;
        }
        let running = running_bundles();
        let previous = self.ivars().grown.borrow().clone();
        let list = self.ivars().registry.borrow().allowed_expanded(
            &running,
            &crate::settings::panel_apps(),
            &previous,
            &self.ivars().menus_open.borrow(),
        );
        let hidden: Vec<String> = running.iter().filter(|app| !list.contains(app)).cloned().collect();
        if hidden.is_empty() {
            return None;
        }
        let grown = layout::grown(&previous, list, &hidden);
        *self.ivars().grown.borrow_mut() = grown.clone();
        Some(grown)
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
        self.apply_restriction();
        // Готовые картинки показываются сразу, чтение строки только обновит панель.
        self.render_panel();
        self.read_panel(epoch, true);
        thread::spawn(move || {
            thread::sleep(PANEL_CHECK_DELAY);
            on_main(move |controller| controller.check_panel_icons(epoch));
        });
    }

    /// Одна сверка на открытие панели: приложения панели на миг показываются под шторкой,
    /// снимаются, изменившиеся картинки заменяются. Мышь в строке или над панелью, открыто меню
    /// или строка занята — сверки нет до следующего открытия.
    fn check_panel_icons(&self, epoch: u64) {
        if !self.is_current(epoch) || self.mode() != Mode::Manual || !restricts() || !crate::permissions::screen_recording_granted() {
            return;
        }
        let over_panel = self.ivars().panel.borrow().as_ref().is_some_and(crate::panel::Panel::contains_mouse);
        if self.ivars().bar.get() != super::state::Bar::Expanded || over_panel || crate::auto_collapse::mouse_in_menu_bar_strip(self.mtm()) {
            log::debug!("панель: сверка пропущена — строка занята, мышь в строке или над панелью");
            return;
        }
        let running = running_bundles();
        let apps: Vec<String> = crate::settings::panel_apps().into_iter().filter(|app| running.contains(app)).collect();
        if apps.is_empty() || crate::windows::any_popup_menu() {
            return;
        }
        let Some(strip) = self.left_strip() else { return };
        if self.dispatch(Event::ShootStart) != Effect::StartShoot {
            return;
        }
        let ids = self.shroud_ids();
        thread::spawn(move || {
            let Some(cover) = crate::capture::screen_rect(strip, &ids) else {
                on_main(move |controller| controller.check_done(epoch, Vec::new(), None));
                return;
            };
            on_main_wait(move |controller| {
                if let Some(shroud) = controller.ivars().shroud.borrow_mut().as_mut() {
                    shroud.show(controller.mtm(), &cover, strip);
                }
                visibility::release();
            });
            thread::sleep(BAR_SETTLE);
            let icons = agent::icon_layout();
            let shown: Vec<IconWindow> = icons
                .iter()
                .filter(|icon| icon.onscreen && app_of(icon).is_some_and(|app| apps.iter().any(|panel| panel == app)))
                .cloned()
                .collect();
            log::debug!("панель: сверка под шторкой, снимаю {}", shown.len());
            let shots = still_shots(shoot_icons(&shown, &ids), &shown);
            let census = census(&icons, None, &[]);
            on_main(move |controller| controller.check_done(epoch, shots, Some(census)));
            thread::sleep(BAR_SETTLE);
            on_main(|controller| {
                if let Some(shroud) = controller.ivars().shroud.borrow_mut().as_mut() {
                    shroud.hide();
                }
            });
        });
    }

    /// Сверка готова: картинки и число значков — в реестр, строка — по ограничению раскрытой
    /// строки. Пока сверяли, попросили свернуть — сворачивается, кликнули копию — она нажимается.
    fn check_done(&self, epoch: u64, shots: Vec<Shot>, census: Option<Vec<Census>>) {
        if let Some(census) = census {
            self.take_census(census);
        }
        self.keep_shots(shots);
        self.dispatch(Event::ShootDone);
        if self.busy() {
            // Шторка глотает мышь: настоящий клик по проявленной копии попал бы в неё.
            if let Some(shroud) = self.ivars().shroud.borrow_mut().as_mut() {
                shroud.hide();
            }
            return;
        }
        if self.collapsed() {
            return;
        }
        self.apply_restriction();
        self.render_panel();
        self.render_editor();
        self.read_panel(epoch, true);
    }

    /// Полоса строки левее `<`, где встают значки, когда ограничение снято: от чёлки или от
    /// левого края экрана.
    fn left_strip(&self) -> Option<CGRect> {
        let right = self.ivars().icons.borrow().iter().find(|icon| icon.name == ANCHOR_AUTOSAVE)?.x;
        let left = self.notch_edge().unwrap_or(0.0).min(right);
        (right > left).then(|| CGRect::new(CGPoint::new(left, 0.0), CGSize::new(right - left, self.bar_height())))
    }

    /// Строка сворачивается: панель прячется, ряды берутся из чтения `icons`, сделанного при
    /// сворачивании, ограничение по свёрнутой строке.
    pub(super) fn panel_before_collapse(&self, icons: &[IconWindow]) {
        self.next_epoch();
        self.ivars().calm.borrow_mut().clear();
        if let Some(panel) = self.ivars().panel.borrow_mut().as_mut() {
            panel.hide();
        }
        self.save_icons(false);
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

    /// Читает строку в фоне: число значков каждого приложения для реестра и снимки нарисованных
    /// иконок левее `<` без картинки. `settle` — строка только что раскрылась, дать ей встать.
    fn read_panel(&self, epoch: u64, settle: bool) {
        if self.ivars().reading.replace(true) {
            // Идущее чтение начато до нового раскрытия и будет выброшено: нужно новое.
            if settle {
                self.ivars().reread.set(true);
            }
            return;
        }
        let known: Vec<(String, f64)> = self.ivars().registry.borrow().widths();
        // Спрятанных спрашиваем о значках, только если Nook их прячет ради панели или уже снимал.
        let mut asked: Vec<String> = known.iter().filter_map(|(key, _)| split_key(key)).map(|(app, _)| app.to_string()).collect();
        let ids = self.shroud_ids();
        // Проявленное у `<` приложение подсвечено или открыто: снимок взял бы подсветку.
        let shoot = self.ivars().kept.borrow().is_none();
        let panel_apps = if self.mode() == Mode::Manual { crate::settings::panel_apps() } else { Vec::new() };
        asked.extend(panel_apps.iter().cloned());
        // Иконка, что только встала на место, ещё может долетать после переноса или появления.
        let calm = self.ivars().calm.borrow().clone();
        let wanted = visibility::wanted();
        let behind_due = self.ivars().behind_at.get().is_none_or(|at| at.elapsed() >= BEHIND_RETRY);
        thread::spawn(move || {
            if settle {
                thread::sleep(BAR_SETTLE);
            }
            let icons = agent::icon_layout();
            let census = census(&icons, wanted.as_deref(), &asked);
            let open = open_panel_apps(&icons, &panel_apps);
            let anchor = icons.iter().find(|icon| icon.name == ANCHOR_AUTOSAVE).map_or(f64::MAX, |anchor| anchor.x);
            let unshot = |icon: &&IconWindow| app_of(icon).is_some() && icon.x < anchor && !known.iter().any(|(key, width)| *key == icon.key && *width == icon.width);
            let missing: Vec<IconWindow> = icons
                .iter()
                .filter(|icon| icon.onscreen)
                .filter(unshot)
                .filter(|icon| calm.iter().any(|(key, x, width)| *key == icon.key && *x == icon.x && *width == icon.width))
                .cloned()
                .collect();
            let missing = if shoot { missing } else { Vec::new() };
            let started = Instant::now();
            let mut shots = still_shots(shoot_icons(&missing, &ids), &missing);
            // Список видимых сменился незадолго до снимка или во время него: иконки ещё ехали.
            if !visibility::calm_since(started, BAR_SETTLE) {
                shots.clear();
            }
            let hidden: Vec<String> = if shoot && behind_due {
                icons.iter().filter(|icon| !icon.onscreen).filter(unshot).map(|icon| icon.key.clone()).collect()
            } else {
                Vec::new()
            };
            on_main(move |controller| {
                // Отклонённое чтение устарело: его иконки за `»` снимать нельзя.
                if controller.apply_reading(epoch, icons, census, open, shots) && !hidden.is_empty() {
                    controller.ivars().behind_at.set(Some(Instant::now()));
                    controller.shoot_behind(hidden);
                }
            });
        });
    }

    /// Новое чтение строки: вердикт сторожа, картинки, ряды, ограничение, вид панели и
    /// редактора. При нарушенном порядке ряды не трогаются. Ложь — чтение не применено.
    fn apply_reading(&self, epoch: u64, icons: Vec<IconWindow>, census: Vec<Census>, open: Vec<String>, shots: Vec<Shot>) -> bool {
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
        self.take_census(census);
        *self.ivars().menus_open.borrow_mut() = open;
        self.keep_shots(shots);
        if self.busy() {
            return false;
        }
        self.take_reading(&icons);
        self.apply_restriction();
        self.render_panel();
        self.render_editor();
        true
    }

    /// Сохраняет картинки на диск, если они менялись; `always` — при выходе, на всякий случай.
    pub(super) fn save_icons(&self, always: bool) {
        let mut registry = self.ivars().registry.borrow_mut();
        if !registry.take_changed() && !always {
            return;
        }
        crate::icon_cache::save(registry.all_shots().map(|(app, index, shot)| (app, index, &*shot.picture, shot.print)));
    }

    /// Картинки с диска — в реестр, один раз на старте.
    pub(super) fn load_icons(&self) {
        let cached = crate::icon_cache::load();
        log::debug!("кэш значков: прочитано {}", cached.len());
        let mut registry = self.ivars().registry.borrow_mut();
        for icon in cached {
            registry.restore(&icon.app, icon.index, icon.picture, icon.width, icon.print);
        }
    }

    /// Число значков каждого запущенного приложения — в реестр; вышедшие забываются.
    fn take_census(&self, census: Vec<Census>) {
        let mut registry = self.ivars().registry.borrow_mut();
        let running: Vec<String> = census.iter().map(|entry| entry.app.clone()).collect();
        registry.forget_missing(&running);
        for entry in census {
            let before = registry.known(&entry.app);
            registry.observe(&entry.app, &entry.pids, entry.count);
            if before != registry.known(&entry.app) {
                log::debug!("реестр: {} {} (значков {:?})", entry.app, if before { "забыто" } else { "известно" }, entry.count);
            }
        }
    }

    fn keep_shots(&self, shots: Vec<Shot>) {
        let mut registry = self.ivars().registry.borrow_mut();
        for (key, size, image) in shots {
            let Some((app, index)) = split_key(&key) else { continue };
            match crate::mask::icon(&image, size) {
                Some((mask, print)) => {
                    if registry.put(app, index, mask, size.width, print) {
                        log::debug!("панель: снимок {key} {}×{} новый", size.width, size.height);
                    }
                    if registry.known(app) {
                        log::debug!("реестр: {app} известно");
                    }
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
        let keys: Vec<String> = icons.iter().map(|icon| icon.key.clone()).collect();
        self.pictures_of_keys(&keys)
    }

    fn pictures_of_keys(&self, keys: &[String]) -> (Vec<u32>, Vec<Retained<NSImage>>) {
        let registry = self.ivars().registry.borrow();
        let found: Vec<(String, Retained<NSImage>)> = keys
            .iter()
            .filter_map(|key| {
                let (app, index) = split_key(key)?;
                registry.shot(app, index).map(|shot| (key.clone(), shot.picture.clone()))
            })
            .collect();
        drop(registry);
        found.into_iter().map(|(key, image)| (self.id_of(&key), image)).unzip()
    }

    /// Копии панели. Ручной режим: известные реестру приложения панели в её порядке, значки
    /// каждого слева направо. Авто: то, что за `»`.
    fn panel_pictures(&self) -> (Vec<u32>, Vec<Retained<NSImage>>) {
        if self.mode() == Mode::Auto {
            return self.pictures_of(&self.rows().panel);
        }
        let registry = self.ivars().registry.borrow();
        let keys: Vec<String> = crate::settings::panel_apps()
            .iter()
            .flat_map(|app| (0..registry.shots_of(app).len()).map(move |index| format!("{app}#{index}")))
            .collect();
        drop(registry);
        self.pictures_of_keys(&keys)
    }

    /// Панель под строкой: копии иконок панели, пока строка раскрыта и у `<` не стоит
    /// проявленное приложение.
    fn render_panel(&self) {
        let (ids, images) = self.panel_pictures();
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
        let (panel_ids, panel_images) = self.panel_pictures();
        let (main_ids, main_images) = self.pictures_of(&self.rows().main);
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
    pub(super) fn clone_clicked(&self, id: u32, button: Button) {
        let Some(key) = self.key_of(id) else { return };
        let reveal = self.mode() == Mode::Manual;
        match self.dispatch(Event::CloneClick { reveal }) {
            Effect::StartPress => {}
            Effect::QueueClick => {
                log::debug!("копия: {key} — идёт сверка, нажму после неё");
                self.ivars().queued_click.set(Some((id, button)));
                return;
            }
            _ => {
                log::debug!("копия: {key} — строка занята, клик пропущен");
                return;
            }
        }
        PRESS_STOP.store(false, Ordering::SeqCst);
        let (ids, height) = (self.shroud_ids(), self.bar_height());
        if !reveal {
            let expected = split_key(&key).and_then(|(app, _)| self.ivars().registry.borrow().count(app));
            thread::spawn(move || {
                press(&key, expected, button, &ids, height);
                on_main(|controller| controller.press_done(None));
            });
            return;
        }
        let Some(app) = key.split_once('#').map(|(app, _)| app.to_string()) else {
            self.press_done(None);
            return;
        };
        self.hide_panel();
        let expected = self.ivars().registry.borrow().count(&app);
        let list = layout::revealed(&self.ivars().sections.borrow(), &app);
        log::debug!("копия: проявляю {app}, кнопка {button:?}");
        visibility::hold(list, move |ok| {
            if !ok {
                on_main(|controller| {
                    controller.restriction_refused();
                    controller.press_done(None);
                });
                return;
            }
            thread::spawn(move || {
                let kept = press_revealed(&key, expected, button);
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

    /// Клик по `<`, перехваченный при открытом меню копии: то же, что обычный клик по `<`.
    pub(crate) fn anchor_tapped(&self) {
        log::debug!("копия: клик по `<` перехвачен — меню закрыл Esc");
        self.dispatch(Event::AnchorClick);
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
        let present = running_bundles();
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

/// Число значков одного запущенного приложения в чтении строки.
struct Census {
    app: String,
    pids: Vec<i32>,
    /// `None` — приложение спрятано и о своих значках молчит.
    count: Option<usize>,
}

/// Запущенные приложения и число их значков. Разрешённое приложение видно в строке целиком,
/// включая значки за `»`; спрятанное из `asked` — по его собственному Accessibility.
fn census(icons: &[IconWindow], wanted: Option<&[String]>, asked: &[String]) -> Vec<Census> {
    let mut apps: Vec<Census> = Vec::new();
    for app in NSWorkspace::sharedWorkspace().runningApplications().iter() {
        let Some(bundle) = app.bundleIdentifier().map(|bundle| bundle.to_string()) else { continue };
        let pid = app.processIdentifier();
        match apps.iter_mut().find(|entry| entry.app == bundle) {
            Some(entry) => entry.pids.push(pid),
            None => apps.push(Census { app: bundle, pids: vec![pid], count: None }),
        }
    }
    for entry in &mut apps {
        entry.pids.sort();
        let allowed = wanted.is_none_or(|list| list.contains(&entry.app));
        entry.count = if allowed {
            Some(icons.iter().filter(|icon| app_of(icon) == Some(entry.app.as_str())).count())
        } else if asked.contains(&entry.app) {
            entry.pids.iter().filter_map(|pid| agent::reported_items(*pid)).reduce(|sum, count| sum + count)
        } else {
            None
        };
    }
    apps
}

/// Приложения панели, видимые в строке, у которых открыто меню какого-нибудь значка.
fn open_panel_apps(icons: &[IconWindow], panel: &[String]) -> Vec<String> {
    let mut open: Vec<String> = Vec::new();
    for icon in icons {
        let Some(app) = app_of(icon).filter(|app| panel.iter().any(|known| known == app)) else { continue };
        if !open.iter().any(|known| known == app) && agent::app_item_open(icon.pid, index_of(&icon.key)) {
            open.push(app.to_string());
        }
    }
    open
}

/// Совпадает ли число значков приложения в строке с реестром. Нет — нажимать по номеру нельзя.
fn count_matches(key: &str, shown: usize, expected: Option<usize>) -> bool {
    let matches = expected.is_none_or(|count| count == shown);
    if !matches {
        log::debug!("копия: {key} — значков в строке {shown}, в реестре {expected:?}, не нажимаю");
    }
    matches
}

/// Приложение и номер значка из ключа `app#номер`.
fn split_key(key: &str) -> Option<(&str, usize)> {
    let (app, index) = key.rsplit_once('#')?;
    Some((app, index.parse().ok()?))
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
/// и ждёт, пока закроются её меню. Нажать не вышло или значков у приложения не столько, сколько
/// в реестре (`expected`), — отдаёт приложение: оно остаётся у `<`, реестр его переснимет.
fn press_revealed(key: &str, expected: Option<usize>, button: Button) -> Option<Kept> {
    let icon = wait_revealed(key);
    let icons = agent::icon_layout();
    let (app, _) = split_key(key)?;
    let own: Vec<&IconWindow> = icons.iter().filter(|icon| icon.onscreen && app_of(icon) == Some(app)).collect();
    if !count_matches(key, own.len(), expected) {
        let first = own.first()?;
        let before = crate::windows::menu_windows_of(first.pid);
        return Some(Kept { app: app.to_string(), pid: first.pid, index: index_of(&first.key), before, opened: false });
    }
    let Some(icon) = icon else {
        log::warn!("копия: {key} не проявилась");
        return None;
    };
    if press_and_wait(&icon, button) {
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
/// за `»` сначала выходит нажатием `»`. Значков у приложения не столько, сколько в реестре
/// (`expected`), — не нажимает: номер мог указывать на другой значок.
fn press(key: &str, expected: Option<usize>, button: Button, ids: &ShroudIds, height: f64) {
    let icons = agent::icon_layout();
    let Some(icon) = icons.iter().find(|icon| icon.key == key).cloned() else {
        log::warn!("копия: иконки {key} в строке нет");
        return;
    };
    let own = icons.iter().filter(|other| app_of(other).is_some() && app_of(other) == app_of(&icon)).count();
    if !count_matches(key, own, expected) {
        return;
    }
    if icon.onscreen {
        press_and_wait(&icon, button);
        return;
    }
    let done = behind_overflow(ids, height, |icons| {
        match icons.iter().find(|icon| icon.key == key).filter(|icon| icon.onscreen) {
            Some(icon) => {
                press_and_wait(icon, button);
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
/// Accessibility; не открылось — настоящим кликом. Правый клик — только настоящий: у
/// Accessibility нет надёжного правого нажатия. Ложь — не открылось ничего.
fn press_and_wait(icon: &IconWindow, button: Button) -> bool {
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
    let by_click = button == Button::Right || needs_click(&app);
    // Ответ Accessibility ненадёжен: приложение с открытым меню отвечает с опозданием и
    // ошибкой. Открылось ли — решает только ожидание окна, иначе второй клик закроет меню.
    let started = Instant::now();
    let mut opened = if by_click {
        click_and_wait(icon, button, index, &before)
    } else {
        agent::press_app_item(icon.pid, index);
        wait_opened(icon.pid, index, &before, PRESS_APPEAR_TIMEOUT)
    };
    let mut by_click = by_click;
    if opened.is_none() && !by_click {
        // Accessibility не открыло ничего за полное время: приложение ждёт события мыши.
        log::debug!("копия: {app} не открылась через Accessibility — дальше настоящим кликом");
        remember_click_app(app.clone());
        if !PRESS_STOP.load(Ordering::SeqCst) {
            opened = click_and_wait(icon, Button::Left, index, &before);
            by_click = opened.is_some();
        }
    }
    let Some(opened) = opened else {
        log::debug!("копия: {} не открылась (окна до нажатия {:?})", icon.key, before.menus);
        return false;
    };
    if !by_click && started.elapsed() > PRESS_APPEAR_TIMEOUT {
        log::debug!("копия: {app} открывается через Accessibility медленно — дальше настоящим кликом");
        remember_click_app(app);
    }
    let how = if by_click { "настоящим кликом" } else { "через Accessibility" };
    match opened {
        Opened::Menu => {
            let popup = crate::windows::popup_menus_of(icon.pid).iter().any(|id| !before.menus.contains(id));
            let is_menu = popup || agent::app_menu_shown(icon.pid, index);
            let kind = if is_menu { "меню" } else { "всплывающее окно" };
            log::debug!("копия: {} открыла {kind} {how}", icon.key);
            // Меню закрывает Esc вместо клика мимо: всплывающее окно может Esc не понимать.
            let _tap = is_menu.then(crate::controller::anchor_and_bar).flatten().map(|(anchor, bar)| {
                let own = CGRect::new(CGPoint::new(icon.x, bar.origin.y), CGSize::new(icon.width, bar.size.height));
                crate::menu_tap::arm(icon.pid, crate::menu_tap::Zones { anchor, own, bar })
            });
            wait_menus_closed(icon.pid, index, &before.menus, is_menu);
        }
        Opened::Window => log::debug!("копия: {} открыла окно приложения {how}", icon.key),
    }
    true
}

/// Настоящий клик и ожидание, что он откроет.
fn click_and_wait(icon: &IconWindow, button: Button, index: usize, before: &Before) -> Option<Opened> {
    real_click(icon, button).then(|| wait_opened(icon.pid, index, before, PRESS_APPEAR_TIMEOUT)).flatten()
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
fn real_click(icon: &IconWindow, button: Button) -> bool {
    let height = agent::bar_height().unwrap_or(0.0);
    let center = CGPoint::new(icon.x + icon.width / 2.0, height / 2.0);
    height > 0.0 && crate::mouse::click_at(center, button)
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

/// Клик по `<` при открытом меню или всплывающем окне копии: закрывает их клавишей Esc и ждёт
/// закрытия. Значок, спрятанный с открытым меню, приложение может так и не узнать о закрытии и
/// больше не открывать меню (Electron).
/// Меню `is_menu` закрывается от клика по `<` само: ему Esc только если не закрылось.
fn close_before_collapse(pid: i32, index: usize, before: &[u32], is_menu: bool) {
    if crate::menu_tap::fired() {
        wait_escape_close(pid, index, before);
        return;
    }
    if !menu_open(pid, index, before) {
        log::debug!("копия: клик по `<` — окна уже закрыты");
        return;
    }
    // Клик по `<` уже закрывает меню само: Esc в приложение без меню даёт звук ошибки.
    let limit = Instant::now() + SELF_CLOSE_TIMEOUT;
    while is_menu && menu_open(pid, index, before) {
        if Instant::now() > limit {
            break;
        }
        thread::sleep(MENU_POLL);
    }
    if is_menu && !menu_open(pid, index, before) {
        log::debug!("копия: клик по `<` — окна закрылись сами");
        return;
    }
    log::debug!("копия: клик по `<` — закрываю окна приложения клавишей Esc");
    crate::mouse::escape_to(pid);
    wait_escape_close(pid, index, before);
}

/// Ждёт, пока окна приложения закроются от отправленного Esc.
fn wait_escape_close(pid: i32, index: usize, before: &[u32]) {
    let limit = Instant::now() + ESCAPE_CLOSE_TIMEOUT;
    while menu_open(pid, index, before) {
        if Instant::now() > limit {
            log::warn!("копия: окна приложения не закрылись от Esc");
            return;
        }
        thread::sleep(MENU_POLL);
    }
}

/// Ждёт, пока закроются меню иконки и все всплывающие окна приложения. Приложения подменяют
/// окно меню на лету, поэтому следим за всеми, а не за одним номером.
/// Клик по `<` прекращает ожидание: строка сворачивается, окно приложения Nook не трогает.
fn wait_menus_closed(pid: i32, index: usize, before: &[u32], is_menu: bool) {
    let limit = Instant::now() + MENU_MAX_OPEN;
    let mut quiet = 0;
    while quiet < MENU_CLOSED_POLLS && Instant::now() < limit {
        if PRESS_STOP.load(Ordering::SeqCst) {
            close_before_collapse(pid, index, before, is_menu);
            return;
        }
        let open = menu_open(pid, index, before);
        crate::menu_tap::set_menu_shown(open);
        quiet = if open { 0 } else { quiet + 1 };
        thread::sleep(MENU_POLL);
    }
    log::debug!("копия: окна приложения закрылись");
}
