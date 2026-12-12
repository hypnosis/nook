//! Машина состояний строки: одно состояние, одна функция переходов. Пишет её только главный
//! поток; фоновые работы сообщают о себе событиями.

/// Состояние строки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Collapsed,
    Expanded,
    /// Копия нажата, работа ждёт окно приложения. `reveal` — приложение проявлено у `<`
    /// (ручной режим), иначе нажато за `»`. `collapse` — пока шло нажатие, просили свернуть.
    Pressing { reveal: bool, collapse: bool },
    /// Приложение не нажалось и стоит у `<`, пока его не откроют и закроют.
    Kept,
    /// Проход снимков: ограничение на миг снято. `click` — во время прохода кликнули копию,
    /// она нажмётся после него.
    Shooting { collapse: bool, click: bool },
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
    /// Клик по копии в панели; `reveal` — ручной режим.
    CloneClick { reveal: bool },
    /// Нажатие закончилось; `kept` — не нажалось, приложение остаётся у `<`.
    PressDone { kept: bool },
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
    /// Начать нажатие копии.
    StartPress,
    /// Перестать ждать окно нажатой копии: строка свернётся, окно Nook не трогает.
    StopPress,
    /// Начать проход снимков.
    StartShoot,
    /// Запомнить кликнутую копию до конца прохода снимков.
    QueueClick,
    /// Нажать копию, кликнутую во время прохода снимков.
    PressQueued,
    /// Оставить приложение у `<`.
    Keep,
    /// Отложить таймер: строку держит работа.
    RearmTimer,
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
        (Expanded | Kept, CloneClick { reveal }) => (Pressing { reveal, collapse: false }, Effect::StartPress),
        (Expanded, ShootStart) => (Shooting { collapse: false, click: false }, Effect::StartShoot),
        (Expanded | Kept, _) => (bar, Effect::None),

        // Пользователь главнее открытого окна: строка сворачивается, окно Nook не трогает.
        (Pressing { reveal, .. }, AnchorClick) => (Pressing { reveal, collapse: true }, Effect::StopPress),
        (Pressing { .. }, Timer) => (bar, Effect::RearmTimer),
        // Клик мимо сам закрывает меню копии: нажатие не прерывается, строка свернётся после.
        (Pressing { reveal, .. }, ClickOutside) => (Pressing { reveal, collapse: true }, Effect::None),
        (Pressing { reveal, collapse }, PressDone { kept }) => match (kept, collapse || reveal) {
            (true, _) if !collapse => (Kept, Effect::Keep),
            (_, true) => (Expanded, Effect::Collapse),
            _ => (Expanded, Effect::None),
        },
        (Pressing { .. }, _) => (bar, Effect::None),

        // Проход короткий и снимает ограничение: просьба свернуть и клик по копии ждут его конца.
        (Shooting { click, .. }, AnchorClick | ClickOutside) => (Shooting { collapse: true, click }, Effect::None),
        (Shooting { collapse, .. }, CloneClick { .. }) => (Shooting { collapse, click: true }, Effect::QueueClick),
        (Shooting { .. }, Timer) => (bar, Effect::RearmTimer),
        (Shooting { collapse: true, .. }, ShootDone) => (Expanded, Effect::Collapse),
        (Shooting { click: true, .. }, ShootDone) => (Expanded, Effect::PressQueued),
        (Shooting { .. }, ShootDone) => (Expanded, Effect::None),
        (Shooting { .. }, _) => (bar, Effect::None),
    }
}

impl Bar {
    /// Идёт работа, которая держит ограничение: нажатие или проход снимков.
    pub fn busy(self) -> bool {
        matches!(self, Bar::Pressing { .. } | Bar::Shooting { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::{next, Bar, Effect, Event};

    const PRESSING: Bar = Bar::Pressing { reveal: true, collapse: false };
    const SHOOTING: Bar = Bar::Shooting { collapse: false, click: false };

    #[test]
    fn anchor_click_stops_press_and_collapses() {
        let (bar, effect) = next(PRESSING, Event::AnchorClick);
        assert_eq!(effect, Effect::StopPress);
        assert_eq!(next(bar, Event::PressDone { kept: false }), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn anchor_click_wins_over_kept() {
        let (bar, _) = next(PRESSING, Event::AnchorClick);
        assert_eq!(next(bar, Event::PressDone { kept: true }), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn not_pressed_app_is_kept() {
        assert_eq!(next(PRESSING, Event::PressDone { kept: true }), (Bar::Kept, Effect::Keep));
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
    fn click_outside_collapses_after_press_without_stopping_it() {
        let pressing = Bar::Pressing { reveal: false, collapse: false };
        let (bar, effect) = next(pressing, Event::ClickOutside);
        assert_eq!(effect, Effect::None);
        assert_eq!(next(bar, Event::PressDone { kept: false }), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn timer_waits_for_press() {
        assert_eq!(next(PRESSING, Event::Timer), (PRESSING, Effect::RearmTimer));
    }

    #[test]
    fn press_behind_overflow_keeps_bar_expanded() {
        let pressing = Bar::Pressing { reveal: false, collapse: false };
        assert_eq!(next(pressing, Event::PressDone { kept: false }), (Bar::Expanded, Effect::None));
    }

    #[test]
    fn second_clone_click_is_ignored_while_pressing() {
        assert_eq!(next(PRESSING, Event::CloneClick { reveal: true }), (PRESSING, Effect::None));
    }

    #[test]
    fn anchor_click_during_shots_collapses_after_them() {
        let (bar, effect) = next(SHOOTING, Event::AnchorClick);
        assert_eq!(effect, Effect::None);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn clone_click_during_shots_is_pressed_after_them() {
        let (bar, effect) = next(SHOOTING, Event::CloneClick { reveal: true });
        assert_eq!(effect, Effect::QueueClick);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::PressQueued));
    }

    #[test]
    fn collapse_during_shots_drops_queued_click() {
        let (bar, _) = next(SHOOTING, Event::CloneClick { reveal: true });
        let (bar, _) = next(bar, Event::AnchorClick);
        assert_eq!(next(bar, Event::ShootDone), (Bar::Expanded, Effect::Collapse));
    }

    #[test]
    fn shots_start_only_on_expanded_bar() {
        assert_eq!(next(PRESSING, Event::ShootStart).1, Effect::None);
        assert_eq!(next(Bar::Collapsed, Event::ShootStart).1, Effect::None);
        assert_eq!(next(Bar::Expanded, Event::ShootStart).1, Effect::StartShoot);
    }
}
