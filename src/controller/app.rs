//! Память о приложениях копий: что открывает каждая кнопка мыши у каждого значка. Живёт, пока
//! работает Nook. Пишет её только главный поток, когда шаг нажатия увидел, что значок открылся.

use std::collections::HashMap;

use super::state::Opened;
use crate::mouse::Button;

/// Что открывали левая и правая кнопка у значков по их ключам.
#[derive(Default)]
pub(super) struct Apps(HashMap<String, [Option<Opened>; 2]>);

impl Apps {
    /// Что открывала кнопка `button` у значка `key`; `None` — ещё ничего не открывала.
    pub(super) fn expects(&self, key: &str, button: Button) -> Option<Opened> {
        self.0.get(key).and_then(|opens| opens[slot(button)])
    }

    /// Запоминает, что открыла кнопка. Первое увиденное остаётся: приложение, у которого
    /// сбилось своё состояние, может открыть другое, и память не должна за ним прыгать.
    pub(super) fn learn(&mut self, key: &str, button: Button, opened: Opened) {
        let opens = self.0.entry(key.to_string()).or_default();
        opens[slot(button)].get_or_insert(opened);
    }
}

fn slot(button: Button) -> usize {
    match button {
        Button::Left => 0,
        Button::Right => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::{Apps, Opened};
    use crate::mouse::Button;

    #[test]
    fn remembers_first_opening_per_button() {
        let mut apps = Apps::default();
        assert_eq!(apps.expects("drive#0", Button::Right), None);
        apps.learn("drive#0", Button::Right, Opened::Menu);
        apps.learn("drive#0", Button::Right, Opened::Popover);
        apps.learn("drive#0", Button::Left, Opened::Popover);
        assert_eq!(apps.expects("drive#0", Button::Right), Some(Opened::Menu));
        assert_eq!(apps.expects("drive#0", Button::Left), Some(Opened::Popover));
        assert_eq!(apps.expects("drive#1", Button::Left), None);
    }
}
