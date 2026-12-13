//! Сворачивание и раскрытие строки, автосворачивание, ⚠ при нарушенном порядке.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{sel, DefinedClass, MainThreadOnly, Message};
use objc2_app_kit::NSScreen;

use super::state::{self, Bar, Effect, Event};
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
        if self.collapsed() {
            return; // показывать нечего — следить незачем
        }
        if self.keeps_expanded() {
            self.cancel_collapse_timer();
        } else if self.ivars().collapse_timer.borrow().is_none() {
            self.arm_collapse_timer();
        }
    }

    /// Клик в чужом приложении вне строки меню сворачивает строку. Не сворачивает, пока строку
    /// держит редактор или открыто меню: клик сначала закрывает меню, спрятать значок с
    /// открытым меню нельзя — приложение может его больше не открыть.
    pub(super) fn mouse_clicked(&self) {
        if self.collapsed() || self.keeps_expanded() || self.kept_menu_open() {
            return;
        }
        if crate::windows::any_popup_menu() {
            log::debug!("строка: клик мимо при открытом меню — не сворачиваю");
            return;
        }
        self.dispatch(Event::ClickOutside);
    }

    /// Таймер коллапса дожил: мышь была вне полосы `COLLAPSE_DELAY`. Мышь снова в строке или над
    /// панелью, или в редакторе работают — нет. Открыто меню оставленного у `<` приложения —
    /// таймер ждёт ещё срок.
    pub(super) fn auto_collapse(&self) {
        self.ivars().collapse_timer.borrow_mut().take();
        if self.collapsed() || self.keeps_expanded() {
            return;
        }
        if self.kept_menu_open() {
            self.arm_collapse_timer();
            return;
        }
        self.dispatch(Event::Timer);
    }

    /// Строку держит мышь на строке или панели и работа в редакторе: окно настроек активно.
    fn keeps_expanded(&self) -> bool {
        auto_collapse::mouse_in_menu_bar_strip(self.mtm())
            || self.mouse_on_panel()
            || self.ivars().settings.borrow().as_ref().is_some_and(|settings| settings.is_layout_active())
    }

    /// Строка свёрнута.
    pub(super) fn collapsed(&self) -> bool {
        self.ivars().bar.get() == Bar::Collapsed
    }

    /// Идёт нажатие копии или проход снимков: они держат ограничение.
    pub(super) fn busy(&self) -> bool {
        self.ivars().bar.get().busy()
    }

    /// Единственный вход в машину состояний строки: событие, переход, снимок для фоновых шагов,
    /// действие.
    pub(super) fn dispatch(&self, event: Event) -> Effect {
        let before = self.ivars().bar.get();
        let (bar, effect) = state::next(before, event);
        log::debug!("строка: {event:?}: {before:?} → {bar:?}, {effect:?}");
        self.ivars().bar.set(bar);
        self.publish_press(bar);
        match effect {
            Effect::None | Effect::StartShoot => {}
            Effect::Expand => self.expand(),
            Effect::Collapse => self.collapse(),
            Effect::RearmTimer => self.arm_collapse_timer(),
            Effect::PressQueued(click) => self.clone_clicked(click.id, click.button),
            Effect::Focus(click) => self.focus_left_open(click),
            Effect::Reveal
            | Effect::Click { .. }
            | Effect::Watch
            | Effect::Close { .. }
            | Effect::Unreveal
            | Effect::EndPress(_) => {
                self.run_press(bar, effect);
                self.publish_press(self.ivars().bar.get());
            }
        }
        effect
    }

    /// Раскрывает строку.
    pub(super) fn expand(&self) {
        let Some(items) = self.items() else { return };
        self.ivars().bar.set(Bar::Expanded);
        log::debug!("строка: раскрываю");
        items.spacer.setLength(NARROW_ITEM_WIDTH);
        status_bar::set_anchor_symbol(&items, self.mtm(), ANCHOR_SYMBOL_SHOWN);
        self.panel_after_expand();
        self.stay_expanded();
    }

    /// Сворачивает строку при целом порядке. `<` спрятан macOS, ещё не размещён или порядок
    /// нарушен — строка остаётся раскрытой и под присмотром.
    pub(super) fn collapse(&self) {
        let Some(items) = self.items() else { return };
        let windows = BarWindows::now();
        let (order, coords) = crate::bar::nook_order(&windows, self.notch_edge(), super::panel::uses_spacer());
        if matches!(order, Order::Hidden | Order::Unknown) {
            log::debug!("строка: не сворачиваю, {order:?} — {coords}");
            self.stay_expanded();
            return;
        }
        if order != Order::Ok || self.ivars().blocked.get() {
            self.show_blocked(order, &coords);
            self.stay_expanded();
            return;
        }
        self.ivars().bar.set(Bar::Collapsed);
        // С ограничением видимости спейсера в строке нет: прячет macOS по списку.
        let spacer_width = if super::panel::uses_spacer() { self.hidden_width() } else { NARROW_ITEM_WIDTH };
        log::debug!("строка: сворачиваю");
        self.panel_before_collapse(windows.icons());
        items.spacer.setLength(spacer_width);
        status_bar::set_anchor_symbol(&items, self.mtm(), ANCHOR_SYMBOL_HIDDEN);
        self.cancel_collapse_timer();
        self.stop_mouse_watch();
        self.watch_order(false);
    }

    /// Строка раскрыта: следим за мышью (автосворачивание) и порядком.
    fn stay_expanded(&self) {
        self.cancel_collapse_timer();
        self.start_mouse_watch();
        self.watch_order(self.ivars().placement_done.get());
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
    pub(super) fn arm_collapse_timer(&self) {
        let timer = Timer::once(self.as_ref(), COLLAPSE_DELAY, sel!(onAutoCollapse:));
        *self.ivars().collapse_timer.borrow_mut() = Some(timer);
    }

    /// Показывает знак блокировки на якоре и оставляет всё как есть.
    /// Порядок нарушен: спейсер узкий, иконки раскрыты, на якоре ⚠.
    pub(super) fn show_blocked(&self, order: Order, coords: &str) {
        if self.collapsed() {
            self.expand();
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
