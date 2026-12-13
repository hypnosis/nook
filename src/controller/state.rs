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
    /// Приложение не нажалось и стоит у `<`, пока его не откроют и закроют.
    Kept,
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
    /// Приложение открывается только настоящим кликом.
    pub by_click: bool,
    /// Пока шло нажатие, просили свернуть строку.
    pub collapse: bool,
    /// Пока было открыто меню, кликнули другой значок строки: его меню откроется повтором клика,
    /// строка остаётся раскрытой.
    pub stay: bool,
    /// Ради нажатия раскрыта `»`: в конце её надо закрыть.
    pub overflow: bool,
    /// Что эта кнопка открывала у значка раньше: не открылось ничего — приложение было не в том
    /// состоянии, клик повторяется один раз.
    pub expect: Option<Opened>,
    /// Клик уже повторён.
    pub retried: bool,
    pub phase: Phase,
}

/// Этап нажатия.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Иконка проявляется у `<` или выходит из-за `»`.
    Revealing,
    /// Нажата через Accessibility, ждём окно.
    PressingAx,
    /// Ушёл настоящий клик, ждём окно.
    Clicking,
    /// Открыто меню или всплывающее окно; ждём закрытия. `menu` — меню, `shown` — оно видно
    /// сейчас: только видимое меню перехватывает клики мимо.
    Open { menu: bool, shown: bool },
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
    /// Всплывающее окно у иконки: Esc оно может не понимать.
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
    /// Таймер автосворачивания дожил: мышь ушла.
    Timer,
    /// Клик в другом приложении вне строки меню.
    ClickOutside,
    /// Клик по копии в панели: `press` — номер нового нажатия, `reveal` — ручной режим,
    /// `by_click` — приложение открывается только настоящим кликом, `expect` — что эта кнопка
    /// открывала у значка раньше.
    CloneClick { click: Click, press: u64, reveal: bool, by_click: bool, expect: Option<Opened> },
    Revealed { press: u64, reveal: Reveal },
    Opened { press: u64, opened: Opened },
    NotOpened { press: u64 },
    /// Меню стало видно или пропало, пока ждём закрытия.
    MenuSeen { press: u64, shown: bool },
    /// Перехват поймал клик мимо открытого меню и отправил Esc; `anchor` — клик по `<`,
    /// `elsewhere` — по другому значку строки.
    MenuTapped { press: u64, anchor: bool, elsewhere: bool },
    /// Окна приложения закрылись.
    Closed { press: u64 },
    /// `»` закрыта.
    Hidden { press: u64 },
    /// Пора снимать иконки.
    ShootStart,
    ShootDone,
    /// Меню оставленного у `<` приложения открыли и закрыли.
    KeptClosed,
}

/// Что сделать после перехода.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Expand,
    /// Свернуть, если порядок цел; иначе строка остаётся раскрытой.
    Collapse,
    /// Отложить таймер: строку держит работа.
    RearmTimer,
    /// Начать проход снимков.
    StartShoot,
    /// Нажать копию, кликнутую во время прохода снимков.
    PressQueued(Click),
    /// Проявить иконку нажатия.
    Reveal,
    /// Нажать иконку через Accessibility и ждать окно.
    PressAx,
    /// Настоящий клик и ожидание окна.
    Click { button: Button, attempt: Attempt },
    /// Ждать, пока окна приложения закроются.
    Watch,
    /// Закрыть окна приложения; `escaped` — перехват уже отправил Esc.
    Close { escaped: bool },
    /// Закрыть `»`, раскрытую ради нажатия.
    Unreveal,
    /// Нажатие кончилось.
    EndPress(After),
}

/// Зачем настоящий клик.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    First,
    /// Accessibility не открыло ничего.
    Fallback,
    /// Клик не открыл того, что эта кнопка открывала раньше.
    Retry,
}

/// Переход: новое состояние и действие.
pub fn next(bar: Bar, event: Event) -> (Bar, Effect) {
    use Bar::*;
    use Event::*;
    match (bar, event) {
        (Collapsed, AnchorClick) => (Expanded, Effect::Expand),
        (Collapsed, _) => (Collapsed, Effect::None),

        (Expanded | Kept, AnchorClick | Timer | ClickOutside) => (bar, Effect::Collapse),
        // Меню оставленного приложения закрыли: оно больше не держится у `<`.
        (Expanded | Kept, KeptClosed) => (Expanded, Effect::Collapse),
        (Expanded | Kept, CloneClick { click, press, reveal, by_click, expect }) => {
            let press = Press {
                id: press,
                click,
                reveal,
                by_click,
                collapse: false,
                stay: false,
                overflow: false,
                expect,
                retried: false,
                phase: Phase::Revealing,
            };
            (Pressing(press), Effect::Reveal)
        }
        (Expanded, ShootStart) => (Shooting { collapse: false, click: None }, Effect::StartShoot),
        (Expanded | Kept, _) => (bar, Effect::None),

        (Pressing(press), event) => pressing(press, event),

        // Проход короткий и снимает ограничение: просьба свернуть и клик по копии ждут его конца.
        (Shooting { click, .. }, AnchorClick | ClickOutside) => (Shooting { collapse: true, click }, Effect::None),
        (Shooting { collapse, .. }, CloneClick { click, .. }) => (Shooting { collapse, click: Some(click) }, Effect::None),
        (Shooting { .. }, Timer) => (bar, Effect::RearmTimer),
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
        | MenuSeen { press, .. }
        | MenuTapped { press, .. }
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
        (_, Event::Timer) => (bar, Effect::RearmTimer),

        // Просьба закрыть одна, откуда бы ни пришла — клик по `<` или мимо: строка свернётся,
        // открытое закрывается. Таймер не закрывает: под ним мышь может быть в окне приложения.
        (Open { .. }, Event::AnchorClick | Event::ClickOutside) => {
            (Bar::Pressing(Press { phase: Closing, ..collapsing }), Effect::Close { escaped: false })
        }
        (Closing | Hiding { .. }, Event::AnchorClick | Event::ClickOutside) => (bar, Effect::None),
        // Просьба до открытия: нажатие не начнётся, а открывшееся окно закроется.
        (_, Event::AnchorClick | Event::ClickOutside) => (Bar::Pressing(collapsing), Effect::None),

        (Revealing, Event::Revealed { reveal: Reveal::Ready { overflow }, .. }) => {
            let press = Press { overflow, ..press };
            if press.collapse {
                return finish(press, After::Collapse);
            }
            let (phase, effect) = match press.click.button == Button::Right || press.by_click {
                true => (Clicking, Effect::Click { button: press.click.button, attempt: Attempt::First }),
                false => (PressingAx, Effect::PressAx),
            };
            (Bar::Pressing(Press { phase, ..press }), effect)
        }
        (Revealing, Event::Revealed { reveal: Reveal::Mismatch, .. }) => finish(press, After::Keep),
        (Revealing, Event::Revealed { reveal: Reveal::Missing, .. }) => finish(press, After::Stay),

        // Accessibility не открыло ничего: приложение ждёт события мыши.
        (PressingAx, Event::NotOpened { .. }) if !press.collapse => {
            with(Clicking, Effect::Click { button: Button::Left, attempt: Attempt::Fallback })
        }
        (Clicking, Event::NotOpened { .. }) if press.expect.is_some() && !press.retried && !press.collapse => {
            let press = Press { retried: true, ..press };
            (Bar::Pressing(press), Effect::Click { button: press.click.button, attempt: Attempt::Retry })
        }
        (PressingAx | Clicking, Event::NotOpened { .. }) => finish(press, After::Keep),
        (PressingAx | Clicking, Event::Opened { opened: Opened::Window, .. }) => finish(press, After::Stay),
        (PressingAx | Clicking, Event::Opened { .. }) if press.collapse => with(Closing, Effect::Close { escaped: false }),
        (PressingAx | Clicking, Event::Opened { opened, .. }) => {
            with(Open { menu: opened == Opened::Menu, shown: true }, Effect::Watch)
        }

        (Open { menu, .. }, Event::MenuSeen { shown, .. }) => with(Open { menu, shown }, Effect::None),
        (Open { .. }, Event::MenuTapped { anchor, elsewhere, .. }) => {
            let press = Press { collapse: press.collapse || anchor, stay: elsewhere, phase: Closing, ..press };
            (Bar::Pressing(press), Effect::Close { escaped: true })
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

/// Чем кончается нажатие: просьба свернуть главнее; клик по другому значку строки оставляет
/// её раскрытой; не нажатое проявленное приложение остаётся у `<`; проявленное у `<` уходит
/// вместе со сворачиванием.
fn end(press: Press, after: After) -> (Bar, Effect) {
    let after = match after {
        _ if press.collapse => After::Collapse,
        _ if press.stay => After::Stay,
        After::Keep if press.reveal => After::Keep,
        _ if press.reveal => After::Collapse,
        _ => After::Stay,
    };
    let bar = if after == After::Keep { Bar::Kept } else { Bar::Expanded };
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
    use super::{next, After, Attempt, Bar, Click, Effect, Event, Opened, Phase, Press, Reveal};
    use crate::mouse::Button;

    const LEFT: Click = Click { id: 7, button: Button::Left };
    const RIGHT: Click = Click { id: 7, button: Button::Right };
    const SHOOTING: Bar = Bar::Shooting { collapse: false, click: None };

    fn start(click: Click, reveal: bool) -> Bar {
        start_expecting(click, reveal, None)
    }

    fn start_expecting(click: Click, reveal: bool, expect: Option<Opened>) -> Bar {
        let (bar, effect) = next(Bar::Expanded, Event::CloneClick { click, press: 1, reveal, by_click: false, expect });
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

    #[test]
    fn left_click_presses_through_accessibility() {
        assert_eq!(next(start(LEFT, true), READY).1, Effect::PressAx);
    }

    #[test]
    fn right_click_is_real_click() {
        assert_eq!(next(start(RIGHT, true), READY).1, Effect::Click { button: Button::Right, attempt: Attempt::First });
    }

    #[test]
    fn accessibility_miss_falls_back_to_left_click() {
        let (_, effect) = run(start(LEFT, true), &[READY, Event::NotOpened { press: 1 }]);
        assert_eq!(effect, Effect::Click { button: Button::Left, attempt: Attempt::Fallback });
    }

    #[test]
    fn real_click_miss_keeps_app() {
        let (bar, effect) = run(start(RIGHT, true), &[READY, Event::NotOpened { press: 1 }]);
        assert_eq!((bar, effect), (Bar::Kept, Effect::EndPress(After::Keep)));
    }

    #[test]
    fn miss_of_button_that_opened_before_retries_once() {
        let bar = start_expecting(RIGHT, true, Some(Opened::Menu));
        let (bar, effect) = run(bar, &[READY, Event::NotOpened { press: 1 }]);
        assert_eq!(effect, Effect::Click { button: Button::Right, attempt: Attempt::Retry });
        assert_eq!(next(bar, Event::NotOpened { press: 1 }), (Bar::Kept, Effect::EndPress(After::Keep)));
    }

    #[test]
    fn retried_click_that_opens_is_watched() {
        let bar = start_expecting(RIGHT, true, Some(Opened::Menu));
        let (bar, effect) = run(bar, &[READY, Event::NotOpened { press: 1 }, MENU]);
        assert_eq!(effect, Effect::Watch);
        assert_eq!(phase(bar), Phase::Open { menu: true, shown: true });
    }

    #[test]
    fn collapse_asked_while_waiting_skips_retry() {
        let bar = start_expecting(RIGHT, true, Some(Opened::Menu));
        let (bar, effect) = run(bar, &[READY, Event::ClickOutside, Event::NotOpened { press: 1 }]);
        assert_eq!((bar, effect), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn opened_menu_is_watched_and_closing_collapses() {
        let (bar, effect) = run(start(RIGHT, true), &[READY, MENU]);
        assert_eq!(effect, Effect::Watch);
        assert_eq!(phase(bar), Phase::Open { menu: true, shown: true });
        assert_eq!(next(bar, Event::Closed { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn anchor_click_with_open_menu_closes_it() {
        let (bar, effect) = run(start(RIGHT, true), &[READY, MENU, Event::AnchorClick]);
        assert_eq!(effect, Effect::Close { escaped: false });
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
        assert_eq!(effect, Effect::Close { escaped: false });
    }

    #[test]
    fn anchor_click_while_waiting_skips_fallback() {
        let (bar, effect) = run(start(LEFT, true), &[READY, Event::AnchorClick, Event::NotOpened { press: 1 }]);
        assert_eq!((bar, effect), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn tapped_click_closes_with_escape_already_sent() {
        let (bar, effect) = run(start(RIGHT, true), &[READY, MENU, Event::MenuTapped { press: 1, anchor: true, elsewhere: false }]);
        assert_eq!(effect, Effect::Close { escaped: true });
        assert_eq!(phase(bar), Phase::Closing);
    }

    #[test]
    fn click_on_other_bar_icon_keeps_bar_expanded() {
        let tapped = Event::MenuTapped { press: 1, anchor: false, elsewhere: true };
        let (bar, _) = run(start(RIGHT, true), &[READY, MENU, tapped]);
        assert_eq!(next(bar, Event::Closed { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Stay)));
    }

    #[test]
    fn stale_step_event_is_ignored() {
        let bar = start(RIGHT, true);
        let stale = Event::Revealed { press: 0, reveal: Reveal::Ready { overflow: false } };
        assert_eq!(next(bar, stale), (bar, Effect::None));
    }

    #[test]
    fn opened_window_ends_press() {
        let (_, effect) = run(start(LEFT, true), &[READY, Event::Opened { press: 1, opened: Opened::Window }]);
        assert_eq!(effect, Effect::EndPress(After::Collapse));
    }

    #[test]
    fn count_mismatch_keeps_app() {
        let (bar, _) = run(start(LEFT, true), &[Event::Revealed { press: 1, reveal: Reveal::Mismatch }]);
        assert_eq!(bar, Bar::Kept);
    }

    #[test]
    fn press_behind_overflow_closes_it_and_stays_expanded() {
        let ready = Event::Revealed { press: 1, reveal: Reveal::Ready { overflow: true } };
        let (bar, effect) = run(start(LEFT, false), &[ready, Event::Opened { press: 1, opened: Opened::Window }]);
        assert_eq!(effect, Effect::Unreveal);
        assert_eq!(next(bar, Event::Hidden { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Stay)));
    }

    #[test]
    fn miss_behind_overflow_is_not_kept() {
        let (bar, effect) = run(start(RIGHT, false), &[READY, Event::NotOpened { press: 1 }]);
        assert_eq!((bar, effect), (Bar::Expanded, Effect::EndPress(After::Stay)));
    }

    #[test]
    fn click_outside_closes_like_anchor_click() {
        let popover = Event::Opened { press: 1, opened: Opened::Popover };
        let (bar, effect) = run(start(LEFT, false), &[READY, popover, Event::ClickOutside]);
        assert_eq!(effect, Effect::Close { escaped: false });
        assert_eq!(phase(bar), Phase::Closing);
        assert_eq!(next(bar, Event::Closed { press: 1 }), (Bar::Expanded, Effect::EndPress(After::Collapse)));
    }

    #[test]
    fn timer_does_not_close_open_window() {
        let popover = Event::Opened { press: 1, opened: Opened::Popover };
        let (bar, _) = run(start(LEFT, true), &[READY, popover]);
        assert_eq!(next(bar, Event::Timer), (bar, Effect::RearmTimer));
    }

    #[test]
    fn timer_waits_for_press() {
        let bar = start(LEFT, true);
        assert_eq!(next(bar, Event::Timer), (bar, Effect::RearmTimer));
    }

    #[test]
    fn second_clone_click_is_ignored_while_pressing() {
        let bar = start(LEFT, true);
        let again = Event::CloneClick { click: RIGHT, press: 2, reveal: true, by_click: false, expect: None };
        assert_eq!(next(bar, again), (bar, Effect::None));
    }

    #[test]
    fn closed_kept_app_leaves_kept_state() {
        assert_eq!(next(Bar::Kept, Event::KeptClosed), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn click_outside_collapses_expanded_bar() {
        assert_eq!(next(Bar::Expanded, Event::ClickOutside), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn anchor_click_during_shots_collapses_after_them() {
        let (bar, effect) = next(SHOOTING, Event::AnchorClick);
        assert_eq!(effect, Effect::None);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn clone_click_during_shots_is_pressed_after_them() {
        let click = Event::CloneClick { click: RIGHT, press: 1, reveal: true, by_click: false, expect: None };
        let (bar, _) = next(SHOOTING, click);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::PressQueued(RIGHT)));
    }

    #[test]
    fn collapse_during_shots_drops_queued_click() {
        let click = Event::CloneClick { click: RIGHT, press: 1, reveal: true, by_click: false, expect: None };
        let (bar, _) = run(SHOOTING, &[click, Event::AnchorClick]);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn shots_start_only_on_expanded_bar() {
        assert_eq!(next(start(LEFT, true), Event::ShootStart).1, Effect::None);
        assert_eq!(next(Bar::Collapsed, Event::ShootStart).1, Effect::None);
        assert_eq!(next(Bar::Expanded, Event::ShootStart).1, Effect::StartShoot);
    }
}
