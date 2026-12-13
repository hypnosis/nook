//! Наблюдатель за приложениями копий: что открыло каждое нажатие и что осталось открытым. Он
//! ничего не решает и пишет в лог расхождения; открыто ли окно сейчас, проверяет экран.

use std::collections::HashMap;

use super::state::Opened;
use crate::mouse::Button;

/// Что наблюдатель знает о значке.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Closed,
    /// Кнопка `button` открыла `opened`; `windows` — его окна, `pid` — процесс приложения.
    Open { button: Button, opened: Opened, pid: i32, windows: Vec<u32> },
}

/// Состояние значков по ключу `app#номер`.
#[derive(Default)]
pub(super) struct Apps(HashMap<String, Seen>);

impl Apps {
    /// Нажатие кнопкой `button` открыло у значка `key` окно вида `opened`.
    pub(super) fn opened(&mut self, key: &str, button: Button, opened: Opened, pid: i32, windows: Vec<u32>) {
        log::debug!("приложение {key}: {button:?} открыла {opened:?}, окна {windows:?}");
        self.0.insert(key.to_string(), Seen::Open { button, opened, pid, windows });
    }

    /// Нажатие значка `key` ничего не открыло.
    pub(super) fn missed(&mut self, key: &str, button: Button) {
        if let Some(Seen::Open { opened, .. }) = self.0.get(key) {
            log::debug!("приложение {key}: {button:?} не открыла ничего, а прежде было открыто {opened:?}");
        }
        self.0.insert(key.to_string(), Seen::Closed);
    }

    /// Закрытие у значка `key` кончилось; `left_open` — что-то осталось на экране.
    pub(super) fn closed(&mut self, key: &str, left_open: bool) {
        if left_open {
            log::debug!("приложение {key}: после закрытия окно осталось открытым");
            return;
        }
        self.0.insert(key.to_string(), Seen::Closed);
    }

    /// Окно, которое кнопка `button` открыла у значка `key`, ещё на экране: процесс приложения.
    /// `onscreen` проверяет окна по экрану; закрытое без Nook наблюдатель забывает.
    pub(super) fn left_open(&mut self, key: &str, button: Button, onscreen: impl Fn(&[u32]) -> bool) -> Option<i32> {
        let Some(Seen::Open { button: opener, opened, pid, windows }) = self.0.get(key) else { return None };
        if !onscreen(windows) {
            log::debug!("приложение {key}: {opened:?} закрыли без Nook");
            self.0.insert(key.to_string(), Seen::Closed);
            return None;
        }
        log::debug!("приложение {key}: {opened:?} от {opener:?} ещё открыто");
        (*opened == Opened::Window && *opener == button).then_some(*pid)
    }
}

#[cfg(test)]
mod tests {
    use super::Apps;
    use crate::controller::state::Opened;
    use crate::mouse::Button;

    #[test]
    fn window_left_open_by_same_button_is_reported() {
        let mut apps = Apps::default();
        apps.opened("drive#0", Button::Left, Opened::Window, 42, vec![7]);
        assert_eq!(apps.left_open("drive#0", Button::Left, |_| true), Some(42));
        assert_eq!(apps.left_open("drive#0", Button::Right, |_| true), None);
    }

    #[test]
    fn window_closed_elsewhere_is_forgotten() {
        let mut apps = Apps::default();
        apps.opened("drive#0", Button::Left, Opened::Window, 42, vec![7]);
        assert_eq!(apps.left_open("drive#0", Button::Left, |_| false), None);
        assert_eq!(apps.left_open("drive#0", Button::Left, |_| true), None);
    }

    #[test]
    fn closed_menu_is_not_focused() {
        let mut apps = Apps::default();
        apps.opened("ollama#0", Button::Left, Opened::Menu, 9, vec![3]);
        apps.closed("ollama#0", false);
        assert_eq!(apps.left_open("ollama#0", Button::Left, |_| true), None);
    }
}
