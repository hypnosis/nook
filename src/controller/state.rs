//! Машина состояний строки: одно состояние, одна функция переходов. Пишет её только главный
//! поток; фоновые шаги ничего не решают — они сообщают результат событием, а следующий шаг
//! выбирает машина. Событие шага несёт номер нажатия: ответ прежнего нажатия отбрасывается.

use crate::mouse::Button;

/// Клик по копии: номер копии и кнопка мыши.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Click {
    pub id: u32,
    pub button: Button,
}

/// Состояние строки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Collapsed,
    Expanded,
    /// Идёт нажатие копии.
    Pressing(Press),
    /// Приложение не нажалось и стоит у `<`, пока его не откроют и закроют. `menu` — его меню
    /// открыто сейчас, `opened` — его уже открывали.
    Kept { menu: bool, opened: bool },
    /// Проход снимков: ограничение на миг снято. `click` — кликнутая во время прохода копия,
    /// она нажмётся после него.
    Shooting { collapse: bool, click: Option<Click> },
}

/// Нажатие копии.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    /// Номер нажатия: события шагов прежних нажатий к этому не относятся.
    pub id: u64,
    pub click: Click,
    /// Приложение проявляется у `<` (ручной режим), иначе выходит из-за `»`.
    pub reveal: bool,
    /// Пока шло нажатие, просили свернуть строку.
    pub collapse: bool,
    /// Ради нажатия раскрыта `»`: в конце её надо закрыть.
    pub overflow: bool,
    pub phase: Phase,
}

/// Этап нажатия.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Иконка проявляется у `<` или выходит из-за `»`.
    Revealing,
    /// Ушёл настоящий клик, ждём окно.
    Clicking,
    /// Открыто меню (`menu`) или всплывающее окно; ждём закрытия.
    Open { menu: bool },
    /// Просили закрыть — кликом по `<` или мимо: окна приложения закрываются.
    Closing,
    /// Нажатие кончилось, `»` закрывается; потом строка делает `then`.
    Hiding { then: After },
}

/// Чем кончилось проявление иконки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reveal {
    /// Иконка нарисована и стоит; `overflow` — ради неё раскрыта `»`.
    Ready { overflow: bool },
    /// Значков приложения не столько, сколько в реестре: номер мог указывать на другой значок.
    Mismatch,
    /// Иконка не появилась.
    Missing,
}

/// Что открыло нажатие.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    Menu,
    /// Всплывающее окно у иконки: само от клика мимо не закрывается, его закрывает Esc.
    Popover,
    /// Обычное окно приложения или другое приложение: ждать его закрытия незачем.
    Window,
}

/// Что сделать со строкой, когда нажатие кончилось.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Stay,
    Collapse,
    /// Оставить приложение у `<`.
    Keep,
}

/// Что случилось.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Пользователь кликнул `<`.
    AnchorClick,
    /// Таймер автосворачивания дожил. `held` — строку держат: мышь на строке или панели,
    /// работа в редакторе.
    Timer { held: bool },
    /// Клик в другом приложении вне строки меню. `held` — строку держат или на экране чьё-то
    /// меню: клик сначала закрывает его.
    ClickOutside { held: bool },
    /// Строку просят раскрыть: редактор настроек или нарушенный порядок.
    ExpandAsked,
    /// Свои элементы строки размещены: стартовое сворачивание.
    Placed,
    /// Строка свернулась: порядок цел.
    CollapseDone,
    /// Клик по копии в панели: `press` — номер нового нажатия, `reveal` — ручной режим,
    /// `left_open` — окно, которое эта кнопка открыла у значка раньше, сейчас на экране.
    CloneClick { click: Click, press: u64, reveal: bool, left_open: bool },
    Revealed { press: u64, reveal: Reveal },
    Opened { press: u64, opened: Opened },
    NotOpened { press: u64 },
    /// Окна приложения закрылись.
    Closed { press: u64 },
    /// `»` закрыта.
    Hidden { press: u64 },
    /// Пора снимать иконки.
    ShootStart,
    ShootDone,
    /// Меню оставленного у `<` приложения открылось или закрылось.
    KeptMenu { open: bool },
}

/// Что сделать после перехода.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Expand,
    /// Свернуть, если порядок цел: удалось — придёт `CollapseDone`; иначе строка остаётся раскрытой.
    Collapse,
    /// Отложить таймер: строку держит работа.
    RearmTimer,
    /// Начать проход снимков.
    StartShoot,
    /// Нажать копию, кликнутую во время прохода снимков.
    PressQueued(Click),
    /// Проявить иконку нажатия.
    Reveal,
    /// Вывести вперёд окно, которое приложение копии держит открытым, без клика по значку.
    Focus(Click),
    /// Настоящий клик и ожидание окна.
    Click { button: Button },
    /// Ждать, пока окна приложения закроются.
    Watch,
    /// Закрыть открытое: меню (`menu`) закрывается само, всплывающее окно — Esc.
    Close { menu: bool },
    /// Закрыть `»`, раскрытую ради нажатия.
    Unreveal,
    /// Нажатие кончилось.
    EndPress(After),
}

/// Переход: новое состояние и действие.
pub fn next(bar: Bar, event: Event) -> (Bar, Effect) {
    use Bar::*;
    use Event::*;
    match (bar, event) {
        (Collapsed, AnchorClick | ExpandAsked) => (Expanded, Effect::Expand),
        (Collapsed, _) => (Collapsed, Effect::None),

        // Держат строку или клик закрывает чьё-то меню: не сворачивать.
        (_, Timer { held: true } | ClickOutside { held: true }) => (bar, Effect::None),

        (Expanded | Kept { .. }, CollapseDone) => (Collapsed, Effect::None),
        (Expanded | Kept { .. }, AnchorClick) => (bar, Effect::Collapse),
        (Expanded, Placed | Timer { .. } | ClickOutside { .. }) => (bar, Effect::Collapse),
        // Спрятать значок с открытым меню нельзя: приложение может его больше не открыть.
        (Kept { menu: true, .. }, Timer { .. }) => (bar, Effect::RearmTimer),
        (Kept { menu: true, .. }, ClickOutside { .. }) => (bar, Effect::None),
        (Kept { .. }, Timer { .. } | ClickOutside { .. }) => (bar, Effect::Collapse),
        (Kept { .. }, KeptMenu { open: true }) => (Kept { menu: true, opened: true }, Effect::None),
        // Меню оставленного приложения открыли и закрыли: оно больше не держится у `<`.
        (Kept { opened: true, .. }, KeptMenu { open: false }) => (Expanded, Effect::Collapse),
        // Окно, открытое этой кнопкой, ещё на экране: клик по значку его бы закрыл.
        (Expanded | Kept { .. }, CloneClick { click, left_open: true, .. }) => (bar, Effect::Focus(click)),
        (Expanded | Kept { .. }, CloneClick { click, press, reveal, .. }) => {
            let press = Press { id: press, click, reveal, collapse: false, overflow: false, phase: Phase::Revealing };
            (Pressing(press), Effect::Reveal)
        }
        (Expanded, ShootStart) => (Shooting { collapse: false, click: None }, Effect::StartShoot),
        (Expanded | Kept { .. }, _) => (bar, Effect::None),

        (Pressing(press), event) => pressing(press, event),

        // Проход короткий и снимает ограничение: просьба свернуть и клик по копии ждут его конца.
        (Shooting { click, .. }, AnchorClick | ClickOutside { .. }) => (Shooting { collapse: true, click }, Effect::None),
        (Shooting { collapse, .. }, CloneClick { click, .. }) => (Shooting { collapse, click: Some(click) }, Effect::None),
        (Shooting { .. }, Timer { .. }) => (bar, Effect::RearmTimer),
        (Shooting { collapse: true, .. }, ShootDone) => (Expanded, Effect::Collapse),
        (Shooting { click: Some(click), .. }, ShootDone) => (Expanded, Effect::PressQueued(click)),
        (Shooting { .. }, ShootDone) => (Expanded, Effect::None),
        (Shooting { .. }, _) => (bar, Effect::None),
    }
}

/// Номер нажатия, к которому относится событие шага; у остальных событий его нет.
fn press_of(event: Event) -> Option<u64> {
    use Event::*;
    match event {
        Revealed { press, .. }
        | Opened { press, .. }
        | NotOpened { press }
        | Closed { press }
        | Hidden { press } => Some(press),
        _ => None,
    }
}

/// Переходы во время нажатия.
fn pressing(press: Press, event: Event) -> (Bar, Effect) {
    use Phase::*;
    let bar = Bar::Pressing(press);
    if press_of(event).is_some_and(|id| id != press.id) {
        return (bar, Effect::None);
    }
    let with = |phase: Phase, effect: Effect| (Bar::Pressing(Press { phase, ..press }), effect);
    let collapsing = Press { collapse: true, ..press };
    match (press.phase, event) {
        (_, Event::Timer { .. }) => (bar, Effect::RearmTimer),

        // Просьба закрыть одна, откуда бы ни пришла — клик по `<` или мимо: строка свернётся,
        // открытое закрывается. Таймер не закрывает: под ним мышь может быть в окне приложения.
        (Open { menu }, Event::AnchorClick | Event::ClickOutside { .. }) => {
            (Bar::Pressing(Press { phase: Closing, ..collapsing }), Effect::Close { menu })
        }
        (Closing | Hiding { .. }, Event::AnchorClick | Event::ClickOutside { .. }) => (bar, Effect::None),
        // Просьба до открытия: нажатие не начнётся, а открывшееся окно закроется.
        (_, Event::AnchorClick | Event::ClickOutside { .. }) => (Bar::Pressing(collapsing), Effect::None),

        (Revealing, Event::Revealed { reveal: Reveal::Ready { overflow }, .. }) => {
            let press = Press { overflow, ..press };
            if press.collapse {
                return finish(press, After::Collapse);
            }
            (Bar::Pressing(Press { phase: Clicking, ..press }), Effect::Click { button: press.click.button })
        }
        (Revealing, Event::Revealed { reveal: Reveal::Mismatch, .. }) => finish(press, After::Keep),
        (Revealing, Event::Revealed { reveal: Reveal::Missing, .. }) => finish(press, After::Stay),

        // Один клик: не открылось — приложение остаётся у `<`, дальше его жмут рукой.
        (Clicking, Event::NotOpened { .. }) => finish(press, After::Keep),
        (Clicking, Event::Opened { opened: Opened::Window, .. }) => finish(press, After::Stay),
        (Clicking, Event::Opened { opened, .. }) => {
            let menu = opened == Opened::Menu;
            match press.collapse {
                true => with(Closing, Effect::Close { menu }),
                false => with(Open { menu }, Effect::Watch),
            }
        }
        (Open { .. } | Closing, Event::Closed { .. }) => finish(press, After::Stay),

        (Hiding { then }, Event::Hidden { .. }) => end(press, then),

        _ => (bar, Effect::None),
    }
}

/// Нажатие кончилось: сначала закрыть `»`, если её раскрывали, потом строка делает `after`.
fn finish(press: Press, after: After) -> (Bar, Effect) {
    if press.overflow {
        return (Bar::Pressing(Press { phase: Phase::Hiding { then: after }, ..press }), Effect::Unreveal);
    }
    end(press, after)
}

/// Чем кончается нажатие: просьба свернуть главнее; не нажатое проявленное приложение остаётся
/// у `<`; проявленное у `<` уходит вместе со сворачиванием.
fn end(press: Press, after: After) -> (Bar, Effect) {
    let after = match after {
        _ if press.collapse => After::Collapse,
        After::Keep if press.reveal => After::Keep,
        _ if press.reveal => After::Collapse,
        _ => After::Stay,
    };
    let bar = if after == After::Keep { Bar::Kept { menu: false, opened: false } } else { Bar::Expanded };
    (bar, Effect::EndPress(after))
}

impl Bar {
    /// Идёт работа, которая держит ограничение: нажатие или проход снимков.
    pub fn busy(self) -> bool {
        matches!(self, Bar::Pressing(_) | Bar::Shooting { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::{next, After, Bar, Click, Effect, Event, Opened, Phase, Press, Reveal};
    use crate::mouse::Button;

    const LEFT: Click = Click { id: 7, button: Button::Left };
    const RIGHT: Click = Click { id: 7, button: Button::Right };
    const SHOOTING: Bar = Bar::Shooting { collapse: false, click: None };
    const KEPT: Bar = Bar::Kept { menu: false, opened: false };
    const OUTSIDE: Event = Event::ClickOutside { held: false };
    const TIMER: Event = Event::Timer { held: false };

    fn clone_click(click: Click, reveal: bool) -> Event {
        Event::CloneClick { click, press: 1, reveal, left_open: false }
    }

    fn start(click: Click, reveal: bool) -> Bar {
        let (bar, effect) = next(Bar::Expanded, clone_click(click, reveal));
        assert_eq!(effect, Effect::Reveal);
        bar
    }

    fn run(mut bar: Bar, events: &[Event]) -> (Bar, Effect) {
        let mut effect = Effect::None;
        for event in events {
            (bar, effect) = next(bar, *event);
        }
        (bar, effect)
    }

    fn phase(bar: Bar) -> Phase {
        match bar {
            Bar::Pressing(Press { phase, .. }) => phase,
            other => panic!("не нажатие: {other:?}"),
        }
    }

    const READY: Event = Event::Revealed { press: 1, reveal: Reveal::Ready { overflow: false } };
    const MENU: Event = Event::Opened { press: 1, opened: Opened::Menu };
    const POPOVER: Event = Event::Opened { press: 1, opened: Opened::Popover };
    const WINDOW: Event = Event::Opened { press: 1, opened: Opened::Window };

    #[test]
    fn both_buttons_press_with_one_real_click() {
        assert_eq!(next(start(LEFT, true), READY).1, Effect::Click { button: Button::Left });
        assert_eq!(next(start(RIGHT, true), READY).1, Effect::Click { button: Button::Right });
    }

    #[test]
    fn miss_keeps_app_without_second_click() {
        let (bar, effect) = run(start(LEFT, true), &[READY, Event::NotOpened { press: 1 }]);
        assert_eq!((bar, effect), (KEPT, Effect::EndPress(After::Keep)));
    }

    #[test]
    fn window_left_open_is_focused_without_click() {
        let click = Event::CloneClick { click: LEFT, press: 1, reveal: true, left_open: true };
        assert_eq!(next(Bar::Expanded, click), (Bar::Expanded, Effect::Focus(LEFT)));
        assert_eq!(next(KEPT, click), (KEPT, Effect::Focus(LEFT)));
    }

    #[test]
    fn opened_menu_is_watched_and_closing_collapses() {
        let (bar, effect) = run(start(RIGHT, true), &[READY, MENU]);
        assert_eq!(effect, Effect::Watch);
        assert_eq!(phase(bar), Phase::Open { menu: true });
        assert_eq!(next(bar, Event::Closed { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn anchor_click_with_open_menu_closes_it() {
        let (bar, effect) = run(start(RIGHT, true), &[READY, MENU, Event::AnchorClick]);
        assert_eq!(effect, Effect::Close { menu: true });
        assert_eq!(next(bar, Event::Closed { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn click_outside_closes_popover_like_anchor_click() {
        let (bar, effect) = run(start(LEFT, false), &[READY, POPOVER, OUTSIDE]);
        assert_eq!(effect, Effect::Close { menu: false });
        assert_eq!(phase(bar), Phase::Closing);
        assert_eq!(next(bar, Event::Closed { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn anchor_click_during_reveal_skips_press() {
        let (bar, effect) = run(start(LEFT, true), &[Event::AnchorClick, READY]);
        assert_eq!((bar, effect), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn anchor_click_while_waiting_closes_what_opens() {
        let (_, effect) = run(start(RIGHT, true), &[READY, Event::AnchorClick, MENU]);
        assert_eq!(effect, Effect::Close { menu: true });
    }

    #[test]
    fn anchor_click_while_waiting_ends_miss_with_collapse() {
        let (bar, effect) = run(start(LEFT, true), &[READY, Event::AnchorClick, Event::NotOpened { press: 1 }]);
        assert_eq!((bar, effect), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn stale_step_event_is_ignored() {
        let bar = start(RIGHT, true);
        let stale = Event::Revealed { press: 0, reveal: Reveal::Ready { overflow: false } };
        assert_eq!(next(bar, stale), (bar, Effect::None));
    }

    #[test]
    fn opened_window_ends_press() {
        let (_, effect) = run(start(LEFT, true), &[READY, WINDOW]);
        assert_eq!(effect, Effect::EndPress(After::Collapse));
    }

    #[test]
    fn count_mismatch_keeps_app() {
        let (bar, _) = run(start(LEFT, true), &[Event::Revealed { press: 1, reveal: Reveal::Mismatch }]);
        assert_eq!(bar, KEPT);
    }

    #[test]
    fn press_behind_overflow_closes_it_and_stays_expanded() {
        let ready = Event::Revealed { press: 1, reveal: Reveal::Ready { overflow: true } };
        let (bar, effect) = run(start(LEFT, false), &[ready, WINDOW]);
        assert_eq!(effect, Effect::Unreveal);
        assert_eq!(next(bar, Event::Hidden { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Stay)));
    }

    #[test]
    fn miss_behind_overflow_is_not_kept() {
        let (bar, effect) = run(start(RIGHT, false), &[READY, Event::NotOpened { press: 1 }]);
        assert_eq!((bar, effect), (Bar::Expanded, Effect::EndPress(After::Stay)));
    }

    #[test]
    fn timer_does_not_close_open_window() {
        let (bar, _) = run(start(LEFT, true), &[READY, POPOVER]);
        assert_eq!(next(bar, TIMER), (bar, Effect::RearmTimer));
    }

    #[test]
    fn timer_waits_for_press() {
        let bar = start(LEFT, true);
        assert_eq!(next(bar, TIMER), (bar, Effect::RearmTimer));
    }

    #[test]
    fn second_clone_click_is_ignored_while_pressing() {
        let bar = start(LEFT, true);
        let again = Event::CloneClick { click: RIGHT, press: 2, reveal: true, left_open: false };
        assert_eq!(next(bar, again), (bar, Effect::None));
    }

    #[test]
    fn kept_app_leaves_after_its_menu_was_opened_and_closed() {
        assert_eq!(next(KEPT, Event::KeptMenu { open: false }), (KEPT, Effect::None));
        let (open, effect) = next(KEPT, Event::KeptMenu { open: true });
        assert_eq!((open, effect), (Bar::Kept { menu: true, opened: true }, Effect::None));
        assert_eq!(next(open, Event::KeptMenu { open: false }), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn open_menu_of_kept_app_holds_bar_except_for_anchor_click() {
        let open = Bar::Kept { menu: true, opened: true };
        assert_eq!(next(open, OUTSIDE), (open, Effect::None));
        assert_eq!(next(open, TIMER), (open, Effect::RearmTimer));
        assert_eq!(next(open, Event::AnchorClick), (open, Effect::Collapse));
        assert_eq!(next(KEPT, TIMER), (KEPT, Effect::Collapse));
    }

    #[test]
    fn held_bar_ignores_timer_and_click_outside() {
        assert_eq!(next(Bar::Expanded, Event::Timer { held: true }), (Bar::Expanded, Effect::None));
        assert_eq!(next(Bar::Expanded, Event::ClickOutside { held: true }), (Bar::Expanded, Effect::None));
        let (bar, _) = run(start(RIGHT, true), &[READY, MENU]);
        assert_eq!(next(bar, Event::ClickOutside { held: true }), (bar, Effect::None));
    }

    #[test]
    fn bar_is_collapsed_only_by_collapse_result() {
        assert_eq!(next(Bar::Expanded, Event::AnchorClick), (Bar::Expanded, Effect::Collapse));
        assert_eq!(next(Bar::Expanded, Event::CollapseDone), (Bar::Collapsed, Effect::None));
        assert_eq!(next(KEPT, Event::CollapseDone), (Bar::Collapsed, Effect::None));
        assert_eq!(next(start(LEFT, true), Event::CollapseDone).1, Effect::None);
    }

    #[test]
    fn expand_request_and_placement_go_through_machine() {
        assert_eq!(next(Bar::Collapsed, Event::ExpandAsked), (Bar::Expanded, Effect::Expand));
        assert_eq!(next(Bar::Expanded, Event::ExpandAsked), (Bar::Expanded, Effect::None));
        assert_eq!(next(Bar::Expanded, Event::Placed), (Bar::Expanded, Effect::Collapse));
        assert_eq!(next(start(LEFT, true), Event::Placed).1, Effect::None);
        assert_eq!(next(SHOOTING, Event::Placed), (SHOOTING, Effect::None));
    }

    #[test]
    fn click_outside_collapses_expanded_bar() {
        assert_eq!(next(Bar::Expanded, OUTSIDE), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn anchor_click_during_shots_collapses_after_them() {
        let (bar, effect) = next(SHOOTING, Event::AnchorClick);
        assert_eq!(effect, Effect::None);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn clone_click_during_shots_is_pressed_after_them() {
        let (bar, _) = next(SHOOTING, clone_click(RIGHT, true));
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::PressQueued(RIGHT)));
    }

    #[test]
    fn collapse_during_shots_drops_queued_click() {
        let (bar, _) = run(SHOOTING, &[clone_click(RIGHT, true), Event::AnchorClick]);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn shots_start_only_on_expanded_bar() {
        assert_eq!(next(start(LEFT, true), Event::ShootStart).1, Effect::None);
        assert_eq!(next(Bar::Collapsed, Event::ShootStart).1, Effect::None);
        assert_eq!(next(Bar::Expanded, Event::ShootStart).1, Effect::StartShoot);
    }
}
