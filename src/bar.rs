//! Вердикт сторожа по элементам Nook в строке: стоит ли `<` правее спейсера и виден ли он.
//! Когда прячет macOS, спейсера в строке нет и сторож смотрит только на `<`.

use crate::agent::IconWindow;
use crate::status_bar::UNPLACED_X;

/// Состояние элементов Nook в строке.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// `<` виден, `|` левее `<`.
    Ok,
    /// Элемента ещё нет или он не размещён: ждём.
    Unknown,
    /// `<` виден, но порядок нарушен.
    Misordered,
    /// `<` за краем или под чёлкой.
    Hidden,
}

/// Иконки строки за один замер; элементы Nook находятся в нём по имени.
pub struct BarWindows(Vec<IconWindow>);

impl BarWindows {
    /// Замер строки сейчас.
    pub fn now() -> Self {
        Self(crate::agent::icon_layout())
    }

    pub fn anchor(&self) -> Option<&IconWindow> {
        self.named(crate::status_bar::ANCHOR_AUTOSAVE)
    }

    /// Все иконки замера.
    pub fn icons(&self) -> &[IconWindow] {
        &self.0
    }

    pub fn spacer(&self) -> Option<&IconWindow> {
        self.named(crate::status_bar::SPACER_AUTOSAVE)
    }

    /// Хоть одна иконка нарисована: строка меню на экране.
    pub fn any_onscreen(&self) -> bool {
        self.0.iter().any(|window| window.onscreen)
    }

    fn named(&self, name: &str) -> Option<&IconWindow> {
        self.0.iter().find(|window| window.name == name)
    }
}

impl From<Vec<IconWindow>> for BarWindows {
    fn from(windows: Vec<IconWindow>) -> Self {
        Self(windows)
    }
}

/// Вердикт по элементам Nook в замере `windows`; строка — их координаты для журнала.
/// `with_spacer` — спейсер в строке и должен стоять левее `<`.
pub fn nook_order(windows: &BarWindows, notch_right: Option<f64>, with_spacer: bool) -> (Order, String) {
    let (anchor, spacer) = (windows.anchor(), windows.spacer());
    let at = |window: Option<&IconWindow>| window.map(|w| format!("{}+{}{}", w.x, w.width, if w.onscreen { "" } else { " скрыт" }));
    let coords = format!("< {:?}, | {:?}, чёлка {notch_right:?}", at(anchor), at(spacer));
    if !windows.any_onscreen() {
        return (Order::Unknown, format!("строка меню скрыта; {coords}"));
    }
    let spacer = if with_spacer { Spacer::In(spacer) } else { Spacer::Gone };
    (classify(anchor, spacer, notch_right), coords)
}

/// Спейсер для вердикта: в строке (возможно, ещё не созданный) или убран.
#[derive(Clone, Copy)]
enum Spacer<'a> {
    In(Option<&'a IconWindow>),
    Gone,
}

fn classify(anchor: Option<&IconWindow>, spacer: Spacer, notch_right: Option<f64>) -> Order {
    let Some(anchor) = anchor else { return Order::Unknown };
    let spacer = match spacer {
        Spacer::In(None) => return Order::Unknown,
        Spacer::In(Some(spacer)) => Some(spacer),
        Spacer::Gone => None,
    };
    if anchor.x == UNPLACED_X || spacer.is_some_and(|spacer| spacer.x == UNPLACED_X) {
        return Order::Unknown;
    }
    if !anchor.onscreen || notch_right.is_some_and(|notch| anchor.x < notch) {
        return Order::Hidden;
    }
    if spacer.is_some_and(|spacer| spacer.x >= anchor.x) {
        return Order::Misordered;
    }
    Order::Ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(x: f64, width: f64, onscreen: bool) -> IconWindow {
        IconWindow { name: String::new(), key: String::new(), pid: 0, x, width, onscreen }
    }

    const NOTCH: Option<f64> = Some(828.0);

    #[test]
    fn expanded_in_order_is_ok() {
        let (a, s) = (window(1102.0, 32.0, true), window(1080.0, 14.0, true));
        assert_eq!(classify(Some(&a), Spacer::In(Some(&s)), NOTCH), Order::Ok);
    }

    #[test]
    fn collapsed_spacer_off_screen_is_ok() {
        let (a, s) = (window(1102.0, 32.0, true), window(-602.0, 1698.0, false));
        assert_eq!(classify(Some(&a), Spacer::In(Some(&s)), NOTCH), Order::Ok);
    }

    #[test]
    fn anchor_left_of_spacer_is_misordered() {
        let (a, s) = (window(900.0, 32.0, true), window(1113.0, 14.0, true));
        assert_eq!(classify(Some(&a), Spacer::In(Some(&s)), NOTCH), Order::Misordered);
    }

    #[test]
    fn anchor_under_notch_is_hidden() {
        let (a, s) = (window(800.0, 32.0, true), window(700.0, 14.0, true));
        assert_eq!(classify(Some(&a), Spacer::In(Some(&s)), NOTCH), Order::Hidden);
    }

    #[test]
    fn anchor_off_screen_is_hidden() {
        let (a, s) = (window(8.0, 32.0, false), window(1155.0, 14.0, true));
        assert_eq!(classify(Some(&a), Spacer::In(Some(&s)), NOTCH), Order::Hidden);
    }

    #[test]
    fn no_notch_checks_only_order() {
        let (a, s) = (window(300.0, 32.0, true), window(200.0, 14.0, true));
        assert_eq!(classify(Some(&a), Spacer::In(Some(&s)), None), Order::Ok);
    }

    #[test]
    fn nook_windows_are_found_by_name() {
        let named = |id: u32, name: &str| IconWindow { name: name.into(), key: name.into(), pid: 0, x: f64::from(id), width: 0.0, onscreen: true };
        let windows = BarWindows::from(vec![
            named(1, "Ollama"),
            named(3, crate::status_bar::SPACER_AUTOSAVE),
            named(4, crate::status_bar::ANCHOR_AUTOSAVE),
        ]);
        let found = (windows.spacer().map(|w| w.x), windows.anchor().map(|w| w.x));
        assert_eq!(found, (Some(3.0), Some(4.0)));
    }

    #[test]
    fn unplaced_or_missing_is_unknown() {
        let (a, s) = (window(0.0, 32.0, true), window(1000.0, 14.0, true));
        assert_eq!(classify(Some(&a), Spacer::In(Some(&s)), NOTCH), Order::Unknown);
        assert_eq!(classify(None, Spacer::In(Some(&s)), NOTCH), Order::Unknown);
        assert_eq!(classify(Some(&s), Spacer::In(None), NOTCH), Order::Unknown);
    }

    #[test]
    fn without_spacer_only_anchor_counts() {
        let a = window(1102.0, 32.0, true);
        assert_eq!(classify(Some(&a), Spacer::Gone, NOTCH), Order::Ok);
        let hidden = window(800.0, 32.0, true);
        assert_eq!(classify(Some(&hidden), Spacer::Gone, NOTCH), Order::Hidden);
    }
}
