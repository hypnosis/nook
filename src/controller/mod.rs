//! Контроллер-делегат: владеет элементами Nook в строке, сворачивает и раскрывает её.
//!
//! Это `NSApplicationDelegate`. Элементы создаются в `applicationDidFinishLaunching:`, и
//! контроллер держит их живыми, пока жив сам.
//!
//! Строка сворачивается только при целом порядке: спейсер строго левее якоря. Иначе она
//! остаётся раскрытой, на якоре `⚠`, и пользователь правит порядок Cmd+drag.
//!
//! Иконки панели показывает своя панель под строкой; поток панели — в `panel.rs`.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::MainThreadMarker;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSButton, NSImage, NSScreen, NSStatusItem, NSSwitch};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSNotification;

use crate::auto_collapse::MouseMonitor;
use crate::agent::IconWindow;
use crate::layout::Sections;
use crate::onboarding::Onboarding;
use crate::panel::Panel;
use crate::shroud::Shroud;
use crate::settings::Settings;
use crate::timer::Timer;
use crate::status_bar::StatusItems;
use crate::strings::{self, Lang};
use crate::tuning::ITEM_MAX_RETRIES;

mod app;
mod collapse;
mod panel;
mod press;
mod startup;
mod state;
mod ui;
mod watchdog;

/// Внутреннее состояние.
/// - `items` появляются после запуска. `bar`: состояние строки.
/// - `monitor` следит за мышью, пока иконки показаны (для автосворачивания).
/// - `collapse_timer` — взведённый таймер коллапса (мышь ушла из полосы).
/// - `lang` — язык интерфейса, определён один раз на старте.
pub struct ControllerIvars {
    items: RefCell<Option<StatusItems>>,
    bar: Cell<state::Bar>,
    monitor: RefCell<Option<MouseMonitor>>,
    collapse_timer: RefCell<Option<Timer>>,
    lang: Lang,
    /// Сколько раз ещё можно пересоздать застрявший якорь.
    anchor_retries: Cell<u32>,
    /// Сколько раз ещё можно пересоздать застрявший спейсер.
    spacer_retries: Cell<u32>,
    /// Сколько проверок размещения прошло без успеха.
    placement_attempts: Cell<u32>,
    /// Порядок элементов Nook нарушен: ничего не прячется, на якоре ⚠.
    blocked: Cell<bool>,
    /// Сколько проверок подряд сторож видит нарушение.
    bad_reads: Cell<u32>,
    /// Когда сменились экраны: строка в это время раскладывается заново.
    screens_changed: Cell<Option<Instant>>,
    /// Стартовое авто-скрытие уже запущено: его зовут и событие NSWindowDidMove, и таймер.
    placement_done: Cell<bool>,
    /// Таймер сторожа: живёт, пока строка раскрыта и элементы Nook размещены.
    order_timer: RefCell<Option<Timer>>,
    /// Таймер проверки размещения на старте: живёт, пока элементы Nook не встали.
    placement_timer: RefCell<Option<Timer>>,
    settings: RefCell<Option<Settings>>,
    /// Окно разрешений: создаётся при запуске, если какого-то разрешения нет.
    onboarding: RefCell<Option<Onboarding>>,
    /// Шторка над полосой панели на время прохода снимков и вторая — над левой частью строки, пока нажата `»`.
    shroud: RefCell<Option<Shroud>>,
    spill: RefCell<Option<Shroud>>,
    panel: RefCell<Option<Panel>>,
    /// Картина строки: прочитанные иконки и прежние иконки спрятанных приложений.
    icons: RefCell<Vec<IconWindow>>,
    /// Ряды строки по приложениям.
    sections: RefCell<Sections>,
    /// Места нарисованных иконок в прошлом чтении строки: снимается только иконка, что стояла там же.
    calm: RefCell<Vec<(String, f64, f64)>>,
    /// Список ограничения раскрытой строки: растёт, пока строка раскрыта.
    grown: RefCell<Vec<String>>,
    /// Приложение, оставленное у `<`: нажатие через Accessibility его не открыло.
    kept: RefCell<Option<panel::Kept>>,
    /// Ключи иконок по номерам, которые получают копии в панели и редакторе.
    keys: RefCell<Vec<String>>,
    /// Реестр значков: число значков каждого приложения и их картинки без фона строки.
    registry: RefCell<crate::registry::Registry<Retained<NSImage>>>,
    /// Приложения панели, у которых в прошлом чтении было открыто меню: их не прятать.
    menus_open: RefCell<Vec<String>>,
    /// Когда в последний раз снимали значки за `»`: нажимать её на каждом чтении нельзя.
    behind_at: Cell<Option<Instant>>,
    /// Сколько нажатий копий было: номер следующего нажатия.
    presses: Cell<u64>,
    /// Данные идущего нажатия копии для его шагов.
    press: RefCell<Option<press::Work>>,
    /// Что открывает каждая кнопка у значков копий.
    apps: RefCell<app::Apps>,
    /// Поколение строки: растёт при каждом сворачивании и раскрытии.
    epoch: Cell<u64>,
    /// Фоновое чтение строки уже идёт.
    reading: Cell<bool>,
    /// Пока шло чтение, строка раскрылась заново: по его концу прочитать ещё раз, дав строке встать.
    reread: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ControllerIvars]
    pub struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSApplicationDelegate for Controller {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            self.launch();
        }
    }

    impl Controller {
        #[unsafe(method(onAnchorClick:))]
        fn on_anchor_click(&self, sender: *mut AnyObject) {
            self.anchor_clicked(sender);
        }

        #[unsafe(method(onToggleLogin:))]
        fn on_toggle_login(&self, _sender: *mut AnyObject) {
            self.toggle_login();
        }

        #[unsafe(method(onOpenSettings:))]
        fn on_open_settings(&self, _sender: *mut AnyObject) {
            self.open_settings();
        }

        #[unsafe(method(onWindowClose:))]
        fn on_window_close(&self, notification: &NSNotification) {
            self.window_closing(notification);
        }

        #[unsafe(method(onWindowFocus:))]
        fn on_window_focus(&self, _notification: &NSNotification) {
            self.refresh_windows();
        }

        #[unsafe(method(onOrderCheck:))]
        fn on_order_check(&self, _timer: *mut AnyObject) {
            self.check_order();
        }

        #[unsafe(method(onScreensChanged:))]
        fn on_screens_changed(&self, _notification: &NSNotification) {
            self.screens_changed();
        }

        #[unsafe(method(onOpenAccessibility:))]
        fn on_open_accessibility(&self, _sender: *mut AnyObject) {
            crate::permissions::open_accessibility_pane();
        }

        #[unsafe(method(onResetPermissions:))]
        fn on_reset_permissions(&self, _sender: *mut AnyObject) {
            self.reset_permissions();
        }

        /// Пункт меню «Выход» — завершаем приложение.
        /// Nook завершается: картинки значков — на диск.
        #[unsafe(method(applicationWillTerminate:))]
        fn application_will_terminate(&self, _notification: &NSNotification) {
            self.save_icons(true);
        }

        #[unsafe(method(onQuit:))]
        fn on_quit(&self, _sender: *mut AnyObject) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        /// Элемент Nook получил место в строке: если размещены оба, стартовая настройка
        /// завершается.
        #[unsafe(method(onWindowMoved:))]
        fn on_window_moved(&self, _notification: &NSNotification) {
            self.finish_placement_if_ready();
        }

        #[unsafe(method(onPlacementCheck:))]
        fn on_placement_check(&self, _timer: *mut AnyObject) {
            self.check_placement();
        }

        #[unsafe(method(onMouseMoved))]
        fn on_mouse_moved(&self) {
            self.mouse_moved();
        }

        #[unsafe(method(onMouseClicked))]
        fn on_mouse_clicked(&self) {
            self.mouse_clicked();
        }

        #[unsafe(method(onAutoCollapse:))]
        fn on_auto_collapse(&self, _timer: *mut AnyObject) {
            self.auto_collapse();
        }

        /// Клик по копии в панели: нажать настоящую иконку.
        #[unsafe(method(onCloneClick:))]
        fn on_clone_click(&self, sender: &NSButton) {
            let event = NSApplication::sharedApplication(self.mtm()).currentEvent();
            let right = event.is_some_and(|event| event.r#type() == objc2_app_kit::NSEventType::RightMouseDown);
            let button = if right { crate::mouse::Button::Right } else { crate::mouse::Button::Left };
            self.clone_clicked(sender.tag() as u32, button);
        }

        #[unsafe(method(onTileDropped:))]
        fn on_tile_dropped(&self, _id: u32) {
            self.tile_dropped();
        }

        #[unsafe(method(onEditorNeedsIcons))]
        fn on_editor_needs_icons(&self) {
            self.editor_needs_icons();
        }

        #[unsafe(method(onToggleShowPanel:))]
        fn on_toggle_show_panel(&self, sender: &NSSwitch) {
            self.show_panel_switched(sender.state() == objc2_app_kit::NSControlStateValueOn);
        }

        #[unsafe(method(onToggleAutomaticLayout:))]
        fn on_toggle_automatic_layout(&self, sender: &NSSwitch) {
            self.automatic_switched(sender.state() == objc2_app_kit::NSControlStateValueOn);
        }

        #[unsafe(method(onOpenScreenRecording:))]
        fn on_open_screen_recording(&self, _sender: *mut AnyObject) {
            crate::permissions::open_screen_recording_pane();
        }
    }
);

/// Выполняет `f` с контроллером на главном потоке: так фоновые потоки отдают ему результат.
pub fn on_main(f: impl FnOnce(&Controller) + Send + 'static) {
    DispatchQueue::main().exec_async(move || with_controller(f));
}

/// Как `on_main`, но ждёт, пока `f` выполнится. Только из фонового потока.
pub fn on_main_wait(f: impl FnOnce(&Controller) + Send) {
    DispatchQueue::main().exec_sync(move || with_controller(f));
}

fn with_controller(f: impl FnOnce(&Controller)) {
    let mtm = MainThreadMarker::new().expect("main queue");
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else { return };
    let delegate: &AnyObject = delegate.as_ref();
    if let Some(controller) = delegate.downcast_ref::<Controller>() {
        f(controller);
    }
}

/// Рамки `<` и строки его экрана в координатах событий (верх главного экрана — 0). Из фонового
/// потока спрашивает главный и ждёт ответа.
pub fn anchor_and_bar() -> Option<(CGRect, CGRect)> {
    let read = |mtm: MainThreadMarker| -> Option<(CGRect, CGRect)> {
        let delegate = NSApplication::sharedApplication(mtm).delegate()?;
        let delegate: &AnyObject = delegate.as_ref();
        let controller = delegate.downcast_ref::<Controller>()?;
        let window = controller.items()?.anchor.button(mtm)?.window()?;
        let (frame, screen) = (window.frame(), window.screen()?.frame());
        let top = objc2_core_graphics::CGDisplayBounds(objc2_core_graphics::CGMainDisplayID()).size.height;
        let y = top - frame.origin.y - frame.size.height;
        Some((
            CGRect::new(CGPoint::new(frame.origin.x, y), CGSize::new(frame.size.width, frame.size.height)),
            CGRect::new(CGPoint::new(screen.origin.x, y), CGSize::new(screen.size.width, frame.size.height)),
        ))
    };
    if let Some(mtm) = MainThreadMarker::new() {
        return read(mtm);
    }
    let found = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = std::sync::Arc::clone(&found);
    DispatchQueue::main().exec_sync(move || {
        let mtm = MainThreadMarker::new().expect("main queue");
        *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = read(mtm);
    });
    let rect = *found.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    rect
}

/// Свои элементы строки: имя (autosave), левый край и ширина окна кнопки. Из фонового потока
/// спрашивает главный и ждёт ответа.
pub fn own_items() -> Vec<(&'static str, f64, f64)> {
    let collect = |mtm: MainThreadMarker| -> Vec<(&'static str, f64, f64)> {
        let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else { return Vec::new() };
        let delegate: &AnyObject = delegate.as_ref();
        let Some(controller) = delegate.downcast_ref::<Controller>() else { return Vec::new() };
        let mut items: Vec<(&'static str, Retained<NSStatusItem>)> = Vec::new();
        if let Some(own) = controller.items() {
            items.push((crate::status_bar::ANCHOR_AUTOSAVE, own.anchor));
            items.push((crate::status_bar::SPACER_AUTOSAVE, own.spacer));
        }
        items
            .into_iter()
            .filter_map(|(name, item)| {
                let frame = item.button(mtm)?.window()?.frame();
                Some((name, frame.origin.x, frame.size.width))
            })
            .collect()
    };
    if let Some(mtm) = MainThreadMarker::new() {
        return collect(mtm);
    }
    let found = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let slot = std::sync::Arc::clone(&found);
    DispatchQueue::main().exec_sync(move || {
        let mtm = MainThreadMarker::new().expect("main queue");
        *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = collect(mtm);
    });
    let items = std::mem::take(&mut *found.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    items
}

impl Controller {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc().set_ivars(ControllerIvars {
            items: RefCell::new(None),
            bar: Cell::new(state::Bar::Expanded),
            monitor: RefCell::new(None),
            collapse_timer: RefCell::new(None),
            lang: strings::detect(),
            anchor_retries: Cell::new(ITEM_MAX_RETRIES),
            spacer_retries: Cell::new(ITEM_MAX_RETRIES),
            placement_attempts: Cell::new(0),
            blocked: Cell::new(false),
            bad_reads: Cell::new(0),
            screens_changed: Cell::new(None),
            placement_done: Cell::new(false),
            order_timer: RefCell::new(None),
            placement_timer: RefCell::new(None),
            settings: RefCell::new(None),
            onboarding: RefCell::new(None),
            shroud: RefCell::new(None),
            spill: RefCell::new(None),
            panel: RefCell::new(None),
            icons: RefCell::new(Vec::new()),
            sections: RefCell::new(Sections::default()),
            calm: RefCell::new(Vec::new()),
            grown: RefCell::new(Vec::new()),
            kept: RefCell::new(None),
            keys: RefCell::new(Vec::new()),
            registry: RefCell::default(),
            menus_open: RefCell::new(Vec::new()),
            behind_at: Cell::new(None),
            presses: Cell::new(0),
            press: RefCell::new(None),
            apps: RefCell::default(),
            epoch: Cell::new(0),
            reading: Cell::new(false),
            reread: Cell::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }

    /// Элементы Nook в строке. Копия: заём отпущен до вызовов AppKit, которые шлют уведомления
    /// синхронно.
    fn items(&self) -> Option<StatusItems> {
        self.ivars().items.borrow().clone()
    }

    /// Правый край чёлки основного экрана, где живут иконки строки; без чёлки — `None`.
    fn notch_edge(&self) -> Option<f64> {
        let screens = NSScreen::screens(self.mtm());
        let area = screens.firstObject()?.auxiliaryTopRightArea();
        (area.size.width > 0.0).then_some(area.origin.x)
    }
}
