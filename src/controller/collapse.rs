//! Сворачивание и раскрытие строки, автосворачивание, ⚠ при нарушенном порядке.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{sel, DefinedClass, MainThreadOnly, Message};
use objc2_app_kit::NSScreen;

use super::Controller;
use crate::auto_collapse::{self, MouseMonitor};
use crate::bar::{BarWindows, Order};
use crate::status_bar::{self, ANCHOR_SYMBOL_BLOCKED, ANCHOR_SYMBOL_HIDDEN, ANCHOR_SYMBOL_SHOWN};
use crate::timer::Timer;
use crate::tuning::{COLLAPSE_DELAY, HIDDEN_WIDTH_SHARE, HIDING_WIDTH_MIN, NARROW_ITEM_WIDTH, SCREEN_WIDTH_FALLBACK};

impl Controller {
    /// Движение мыши (от монитора). Работает только когда иконки показаны.
    /// Мышь в полосе строки меню → гасим таймер коллапса. Мышь ушла → взводим.
    pub(super) fn mouse_moved(&self) {
        if self.ivars().hidden.get() {
            return; // показывать нечего — следить незачем
        }
        if self.keeps_expanded() {
            self.cancel_collapse_timer();
        } else if self.ivars().collapse_timer.borrow().is_none() {
            self.arm_collapse_timer();
        }
    }

    /// Таймер коллапса дожил: мышь была вне полосы `COLLAPSE_DELAY`. Мышь снова в строке или над
    /// панелью, или в редакторе работают — нет. Пока идёт нажатие копии или открыто меню
    /// проявленного приложения, сворачивание откладывается на тот же срок.
    pub(super) fn auto_collapse(&self) {
        self.ivars().collapse_timer.borrow_mut().take();
        if self.ivars().hidden.get() || self.keeps_expanded() {
            return;
        }
        if super::panel::is_busy() || self.kept_menu_open() {
            self.arm_collapse_timer();
            return;
        }
        self.toggle();
    }

    /// Строку держит мышь на строке или панели и работа в редакторе: окно настроек активно.
    fn keeps_expanded(&self) -> bool {
        auto_collapse::mouse_in_menu_bar_strip(self.mtm())
            || self.mouse_on_panel()
            || self.ivars().settings.borrow().as_ref().is_some_and(|settings| settings.is_layout_active())
    }

    /// Переключает видимость зоны слева от якоря — с проверкой порядка.
    pub(super) fn toggle(&self) {
        let Some(items) = self.items() else {
            log::debug!("toggle: айтемы ещё не созданы — игнор");
            return;
        };

        let going_to_hide = !self.ivars().hidden.get();

        // Прячем только при целом порядке. `<` спрятан macOS или ещё не размещён — ждём.
        // Пока открыто окно нажатой копии или идёт проход снимков, строка свернётся после них.
        if going_to_hide && super::panel::is_busy() {
            log::debug!("строка: занято — сверну, как только освободится");
            super::panel::collapse_when_free();
            return;
        }
        let windows = going_to_hide.then(BarWindows::now);
        if let Some(windows) = &windows {
            let (order, coords) = crate::bar::nook_order(windows, self.notch_edge(), super::panel::uses_spacer());
            if matches!(order, Order::Hidden | Order::Unknown) {
                log::debug!("строка: не сворачиваю, {order:?} — {coords}");
                return;
            }
            if order != Order::Ok || self.ivars().blocked.get() {
                self.show_blocked(order, &coords);
                return;
            }
        }

        self.ivars().hidden.set(going_to_hide);
        // С ограничением видимости спейсера в строке нет: прячет macOS по списку.
        let (spacer_width, anchor_symbol) = if going_to_hide && super::panel::uses_spacer() {
            (self.hidden_width(), ANCHOR_SYMBOL_HIDDEN)
        } else if going_to_hide {
            (NARROW_ITEM_WIDTH, ANCHOR_SYMBOL_HIDDEN)
        } else {
            (NARROW_ITEM_WIDTH, ANCHOR_SYMBOL_SHOWN)
        };

        log::debug!("строка: {}", if going_to_hide { "сворачиваю" } else { "раскрываю" });
        if let Some(windows) = &windows {
            self.panel_before_collapse(windows.icons());
        }
        items.spacer.setLength(spacer_width);
        status_bar::set_anchor_symbol(&items, self.mtm(), anchor_symbol);
        if !going_to_hide {
            self.panel_after_expand();
        }

        // Смена состояния гасит взведённый таймер коллапса.
        self.cancel_collapse_timer();
        // Показали → следим за мышью (для автосворачивания). Скрыли → перестаём.
        if going_to_hide {
            self.stop_mouse_watch();
        } else {
            self.start_mouse_watch();
        }
        // Сторож нужен, пока строка раскрыта: перед сворачиванием порядок проверяет сам `toggle`.
        self.watch_order(!going_to_hide && self.ivars().placement_done.get());
    }

    /// Запускает монитор мыши, если ещё не запущен.
    fn start_mouse_watch(&self) {
        if self.ivars().monitor.borrow().is_some() {
            return;
        }
        let target: Retained<AnyObject> = self.retain().into_super().into();
        *self.ivars().monitor.borrow_mut() = Some(MouseMonitor::start(target));
    }

    /// Останавливает монитор мыши.
    fn stop_mouse_watch(&self) {
        if let Some(mut monitor) = self.ivars().monitor.borrow_mut().take() {
            monitor.stop();
        }
    }

    /// Гасит взведённый таймер коллапса, если он есть.
    pub(super) fn cancel_collapse_timer(&self) {
        self.ivars().collapse_timer.borrow_mut().take();
    }

    /// Взводит таймер коллапса (мышь ушла из полосы). Через COLLAPSE_DELAY
    /// сработает onAutoCollapse: и свернёт, если мышь не вернулась.
    fn arm_collapse_timer(&self) {
        let timer = Timer::once(self.as_ref(), COLLAPSE_DELAY, sel!(onAutoCollapse:));
        *self.ivars().collapse_timer.borrow_mut() = Some(timer);
    }

    /// Показывает знак блокировки на якоре и оставляет всё как есть.
    /// Порядок нарушен: спейсер узкий, иконки раскрыты, на якоре ⚠.
    pub(super) fn show_blocked(&self, order: Order, coords: &str) {
        if self.ivars().hidden.get() {
            self.toggle();
        }
        let Some(items) = self.items() else { return };
        items.spacer.setLength(NARROW_ITEM_WIDTH);
        status_bar::set_anchor_symbol(&items, self.mtm(), ANCHOR_SYMBOL_BLOCKED);
        if !self.ivars().blocked.replace(true) {
            log::error!("СТОП: {order:?} — скрытие заблокировано, показываю ⚠ ({coords})");
        }
    }

    /// Ширина спейсера в скрытом состоянии: доля экрана. Элемент шире половины экрана macOS
    /// выбрасывает из строки.
    pub(super) fn hidden_width(&self) -> f64 {
        let screen_width = NSScreen::mainScreen(self.mtm())
            .map(|screen| screen.frame().size.width)
            .unwrap_or(SCREEN_WIDTH_FALLBACK);
        (screen_width * HIDDEN_WIDTH_SHARE).max(HIDING_WIDTH_MIN)
    }
}
