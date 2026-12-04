//! Модель раскладки: какие приложения правее `<`, в основном ряду и в панели, и кого разрешает
//! ограничение видимости в каждом состоянии строки.
//!
//! ```text
//! Ручной режим:  [ основной ряд ] <  [ справа ]      панель — список приложений, в строке не видна
//! Авто:          [ за » ]  »  [ основной ряд ] <  [ справа ]
//! ```

use crate::agent::IconWindow;
use crate::status_bar::ANCHOR_AUTOSAVE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// В панели приложения из списка; строку прячет ограничение видимости.
    Manual,
    /// В панели то, что не влезло: стоит за системной `»`.
    Auto,
}

/// Иконки панели и основного ряда, слева направо.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub panel: Vec<IconWindow>,
    pub main: Vec<IconWindow>,
}

/// Авто: в панели то, что левее `<` ушло за системную `»`, остальное — основной ряд.
pub fn overflow_rows(icons: &[IconWindow]) -> Rows {
    let Some(anchor) = icons.iter().find(|icon| icon.name == ANCHOR_AUTOSAVE) else { return Rows::default() };
    let mut rows = Rows::default();
    for icon in icons.iter().filter(|icon| icon.pid != anchor.pid && icon.x < anchor.x) {
        if icon.onscreen { rows.main.push(icon.clone()) } else { rows.panel.push(icon.clone()) }
    }
    rows
}

// --- Ограничение видимости: три ряда по приложениям ---------------------------------------

/// Приложение иконки — часть ключа до `#`. У системного значка его нет: такие держит macOS.
pub fn app_of(icon: &IconWindow) -> Option<&str> {
    if !icon.name.is_empty() {
        return None;
    }
    icon.key.split_once('#').map(|(app, _)| app)
}

/// Строка по приложениям: правее `<`, основной ряд левее `<` и панель. Ряд приложения с
/// иконками по обе стороны `<` — «правее»: прячется всё приложение целиком.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sections {
    pub visible: Vec<String>,
    pub main: Vec<String>,
    pub panel: Vec<String>,
}

/// Сводит чтение строки с прошлой картиной. Спрятанное приложение отдаёт прежние рамки,
/// поэтому его иконки берутся из прошлой картины, пока оно запущено; видимое — из чтения.
pub fn merge(
    previous: &[IconWindow],
    read: &[IconWindow],
    shown: impl Fn(&str) -> bool,
    running: impl Fn(&str) -> bool,
) -> Vec<IconWindow> {
    let honest = |icon: &&IconWindow| app_of(icon).is_none_or(&shown);
    let mut icons: Vec<IconWindow> = read.iter().filter(honest).cloned().collect();
    let kept = previous
        .iter()
        .filter(|icon| app_of(icon).is_some_and(|app| !shown(app) && running(app)))
        .filter(|icon| !icons.iter().any(|other| other.key == icon.key));
    icons.extend(kept.cloned().collect::<Vec<_>>());
    icons.sort_by(|a, b| a.x.total_cmp(&b.x));
    icons
}

/// Делит картину строки на ряды. `anchor_x` — левый край `<`, `panel` — приложения панели из
/// настроек в их порядке. Закрытые приложения панели в ряд не попадают.
pub fn sections(icons: &[IconWindow], anchor_x: f64, panel: &[String]) -> Sections {
    let mut visible: Vec<String> = Vec::new();
    let mut left: Vec<String> = Vec::new();
    for icon in icons {
        let Some(app) = app_of(icon) else { continue };
        let row = if icon.x >= anchor_x { &mut visible } else { &mut left };
        if !row.iter().any(|known| known == app) {
            row.push(app.to_string());
        }
    }
    left.retain(|app| !visible.contains(app));
    let panel: Vec<String> = panel.iter().filter(|app| left.contains(app)).cloned().collect();
    let main = left.into_iter().filter(|app| !panel.contains(app)).collect();
    Sections { visible, main, panel }
}

/// Кого разрешить: `None` — строка целиком, без ограничения.
/// - Свёрнуто — только правее `<`.
/// - Раскрыто, ручной режим — все запущенные, кроме панели.
/// - Раскрыто, авто — строка целиком: панель стоит за системной `»`.
pub fn allowed(collapsed: bool, mode: Mode, sections: &Sections, running: &[String]) -> Option<Vec<String>> {
    if collapsed {
        return Some(sections.visible.clone());
    }
    if mode == Mode::Auto || sections.panel.is_empty() {
        return None;
    }
    Some(running.iter().filter(|app| !sections.panel.contains(app)).cloned().collect())
}

/// Список раскрытой строки только растёт: закрывшееся приложение остаётся в нём, чтобы
/// запуск и выход фоновых приложений не перестраивали строку. Приложения панели из него
/// уходят всегда.
pub fn grown(previous: &[String], list: Vec<String>, panel: &[String]) -> Vec<String> {
    let mut grown: Vec<String> = previous.iter().cloned().chain(list).filter(|app| !panel.contains(app)).collect();
    grown.sort();
    grown.dedup();
    grown
}

/// На время меню копии: видны только правее `<` и `app`, он встаёт вплотную к `<`.
pub fn revealed(sections: &Sections, app: &str) -> Vec<String> {
    let mut allowed = sections.visible.clone();
    allowed.push(app.to_string());
    allowed
}

/// Новый список панели после броска. `dropped` — приложения панели редактора слева направо,
/// `present` — приложения, что сейчас в строке. Закрытое приложение держит место: встаёт
/// правее того, кто был его левым соседом.
pub fn edited_panel(previous: &[String], dropped: &[String], present: &[String]) -> Vec<String> {
    let mut panel: Vec<String> = Vec::new();
    for app in dropped {
        if !panel.contains(app) {
            panel.push(app.clone());
        }
    }
    for (place, app) in previous.iter().enumerate() {
        if present.contains(app) || panel.contains(app) {
            continue;
        }
        let neighbour = previous[..place].iter().rev().find_map(|left| panel.iter().position(|kept| kept == left));
        panel.insert(neighbour.map_or(0, |at| at + 1), app.clone());
    }
    panel
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status_bar::SPACER_AUTOSAVE;

    const OWN: i32 = 1;

    fn icon(key: &str, x: f64, onscreen: bool) -> IconWindow {
        IconWindow { name: String::new(), key: key.into(), pid: 2, x, width: 30.0, onscreen }
    }

    fn own(name: &str, x: f64) -> IconWindow {
        IconWindow { name: name.into(), key: name.into(), pid: OWN, x, width: 12.0, onscreen: true }
    }

    fn keys(icons: &[IconWindow]) -> Vec<&str> {
        icons.iter().map(|icon| icon.key.as_str()).collect()
    }

    fn strings(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| (*key).to_string()).collect()
    }

    #[test]
    fn expanded_list_only_grows_and_drops_panel_apps() {
        let previous = strings(&["a.closed", "b.main", "c.now.panel"]);
        let list = strings(&["b.main", "d.new"]);
        let panel = strings(&["c.now.panel"]);
        assert_eq!(grown(&previous, list, &panel), strings(&["a.closed", "b.main", "d.new"]));
    }

    #[test]
    fn auto_panel_is_behind_overflow() {
        let icons = vec![
            icon("a", 860.0, false),
            icon("b", 890.0, true),
            own(SPACER_AUTOSAVE, 992.0),
            own(ANCHOR_AUTOSAVE, 1004.0),
            icon("clock", 1040.0, true),
        ];
        let rows = overflow_rows(&icons);
        assert_eq!((keys(&rows.panel), keys(&rows.main)), (vec!["a"], vec!["b"]));
    }

    #[test]
    fn no_anchor_means_nothing_to_split() {
        assert_eq!(overflow_rows(&[icon("a", 860.0, false)]), Rows::default());
    }

    // --- ограничение видимости ---

    fn app(bundle: &str, index: usize, x: f64) -> IconWindow {
        IconWindow { name: String::new(), key: format!("{bundle}#{index}"), pid: 2, x, width: 30.0, onscreen: true }
    }

    fn system(name: &str, x: f64) -> IconWindow {
        IconWindow { name: name.into(), key: format!("{name}#0"), pid: 3, x, width: 30.0, onscreen: true }
    }

    const ANCHOR: f64 = 1000.0;

    fn line() -> Vec<IconWindow> {
        vec![
            app("panel.a", 0, 800.0),
            app("main.b", 0, 850.0),
            app("main.c", 0, 900.0),
            own(ANCHOR_AUTOSAVE, ANCHOR),
            app("right.d", 0, 1030.0),
            system("clock", 1100.0),
        ]
    }

    #[test]
    fn rows_follow_anchor_and_panel_list() {
        let rows = sections(&line(), ANCHOR, &strings(&["panel.a", "closed.z"]));
        assert_eq!(rows.visible, strings(&["right.d"]));
        assert_eq!(rows.main, strings(&["main.b", "main.c"]));
        assert_eq!(rows.panel, strings(&["panel.a"]));
    }

    #[test]
    fn app_on_both_sides_counts_as_visible() {
        let mut icons = line();
        icons.push(app("right.d", 1, 950.0));
        let rows = sections(&icons, ANCHOR, &strings(&["right.d"]));
        assert_eq!((rows.visible, rows.panel), (strings(&["right.d"]), Vec::<String>::new()));
    }

    #[test]
    fn collapsed_allows_only_right_of_anchor() {
        let rows = sections(&line(), ANCHOR, &strings(&["panel.a"]));
        assert_eq!(allowed(true, Mode::Manual, &rows, &[]), Some(strings(&["right.d"])));
    }

    #[test]
    fn expanded_hides_only_panel() {
        // Сценарий 1–2: иконок больше или меньше — панель та же, в строке её не видно.
        let rows = sections(&line(), ANCHOR, &strings(&["panel.a"]));
        let running = strings(&["panel.a", "main.b", "main.c", "right.d", "new.e"]);
        let expected = strings(&["main.b", "main.c", "right.d", "new.e"]);
        assert_eq!(allowed(false, Mode::Manual, &rows, &running), Some(expected));
    }

    #[test]
    fn expanded_without_panel_or_in_auto_lifts_restriction() {
        let rows = sections(&line(), ANCHOR, &[]);
        assert_eq!(allowed(false, Mode::Manual, &rows, &strings(&["main.b"])), None);
        let rows = sections(&line(), ANCHOR, &strings(&["panel.a"]));
        assert_eq!(allowed(false, Mode::Auto, &rows, &strings(&["main.b"])), None);
    }

    #[test]
    fn reveal_shows_app_next_to_anchor() {
        // Сценарий 3: на время меню видно правее `<` и нажатое приложение.
        let rows = sections(&line(), ANCHOR, &strings(&["panel.a"]));
        assert_eq!(revealed(&rows, "panel.a"), strings(&["right.d", "panel.a"]));
    }

    #[test]
    fn hidden_app_keeps_previous_icons_while_running() {
        let previous = line();
        let mut read = line();
        read[0].x = 999.0;
        read.retain(|icon| icon.key != "main.c#0");
        let shown = |app: &str| app != "panel.a" && app != "main.c";
        let merged = merge(&previous, &read, shown, |app| app != "main.c");
        let keys: Vec<&str> = merged.iter().map(|icon| icon.key.as_str()).collect();
        assert_eq!(keys, vec!["panel.a#0", "main.b#0", ANCHOR_AUTOSAVE, "right.d#0", "clock#0"]);
        assert_eq!(merged[0].x, 800.0);
    }

    #[test]
    fn drop_edits_panel_and_closed_app_keeps_place() {
        // Сценарии 7 и 8: брошенная встаёт, куда бросили; закрытая держит место.
        let previous = strings(&["a", "closed", "b"]);
        let dropped = strings(&["a", "c", "b"]);
        let present = strings(&["a", "b", "c"]);
        assert_eq!(edited_panel(&previous, &dropped, &present), strings(&["a", "closed", "c", "b"]));
    }

    #[test]
    fn drop_out_of_panel_removes_app() {
        let previous = strings(&["a", "b"]);
        assert_eq!(edited_panel(&previous, &strings(&["a"]), &strings(&["a", "b"])), strings(&["a"]));
    }
}
