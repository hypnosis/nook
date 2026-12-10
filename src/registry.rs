//! Реестр значков строки меню: единственная память о значках и их картинках.
//! Панель, редактор и ограничение видимости считаются только из него. Без AppKit.

use std::collections::HashMap;

/// Картинка значка, ширина, при которой она снята, и отпечаток её пикселей.
pub struct Shot<P> {
    pub picture: P,
    pub width: f64,
    pub print: u64,
}

/// Что Nook знает о запущенном приложении.
#[derive(Default)]
struct Live {
    /// Процессы приложения в прошлом чтении: смена — перезапуск.
    pids: Vec<i32>,
    /// Подтверждённое число значков текущих процессов; `None` — ещё не видели.
    count: Option<usize>,
    /// Число значков, увиденное один раз и ждущее подтверждения вторым чтением.
    candidate: Option<usize>,
}

pub struct Registry<P> {
    /// Картинки по приложению и номеру значка: переживают перезапуск приложения.
    shots: HashMap<(String, usize), Shot<P>>,
    live: HashMap<String, Live>,
    /// Картинки менялись с прошлого сохранения на диск.
    changed: bool,
}

impl<P> Default for Registry<P> {
    fn default() -> Self {
        Self { shots: HashMap::new(), live: HashMap::new(), changed: false }
    }
}

impl<P> Registry<P> {
    /// Одно чтение приложения: его живые процессы и число значков, если оно известно —
    /// из Accessibility самого приложения или из строки. `None` — приложение молчит и не видно.
    /// Число становится правдой, только когда держится два чтения подряд; новое число стирает
    /// картинки приложения: номера значков могли сдвинуться. Ноль картинок не стирает —
    /// значки ещё не нарисованы или приложение перезапускается.
    pub fn observe(&mut self, app: &str, pids: &[i32], count: Option<usize>) {
        if pids.is_empty() {
            self.live.remove(app);
            return;
        }
        let live = self.live.entry(app.to_string()).or_default();
        if live.pids != pids {
            live.pids = pids.to_vec();
            live.count = None;
            live.candidate = None;
        }
        let Some(count) = count else { return };
        if live.count == Some(count) {
            live.candidate = None;
            return;
        }
        if live.candidate != Some(count) {
            live.candidate = Some(count);
            return;
        }
        live.candidate = None;
        live.count = Some(count);
        if count > 0 && self.cached(app) != count {
            self.shots.retain(|(owner, _), _| owner != app);
            self.changed = true;
        }
    }

    /// Приложение больше не запущено: оно не известно, картинки остаются до перезапуска.
    pub fn forget_missing(&mut self, running: &[String]) {
        self.live.retain(|app, _| running.contains(app));
    }

    /// Снимок значка `index` приложения `app`. Ложь — картинка та же, что была.
    pub fn put(&mut self, app: &str, index: usize, picture: P, width: f64, print: u64) -> bool {
        let key = (app.to_string(), index);
        let same = self.shots.get(&key).is_some_and(|shot| shot.print == print && shot.width == width);
        if !same {
            self.shots.insert(key, Shot { picture, width, print });
            self.changed = true;
        }
        !same
    }

    /// Картинка из кэша на диске: не считается изменением.
    pub fn restore(&mut self, app: &str, index: usize, picture: P, width: f64, print: u64) {
        self.shots.insert((app.to_string(), index), Shot { picture, width, print });
    }

    /// Менялись ли картинки с прошлого вызова: пора сохранить на диск.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Все картинки: приложение, номер и снимок.
    pub fn all_shots(&self) -> impl Iterator<Item = (&str, usize, &Shot<P>)> {
        self.shots.iter().map(|((app, index), shot)| (app.as_str(), *index, shot))
    }

    /// Картинка значка `index` приложения `app`, известного или нет.
    pub fn shot(&self, app: &str, index: usize) -> Option<&Shot<P>> {
        self.shots.get(&(app.to_string(), index))
    }

    /// Ключи `app#номер` всех картинок и ширины, при которых они сняты.
    pub fn widths(&self) -> Vec<(String, f64)> {
        self.shots.iter().map(|((app, index), shot)| (format!("{app}#{index}"), shot.width)).collect()
    }

    /// Подтверждённое число значков приложения.
    pub fn count(&self, app: &str) -> Option<usize> {
        self.live.get(app).and_then(|live| live.count)
    }

    /// Известно ли приложение: у текущих процессов хотя бы один значок и все сняты.
    pub fn known(&self, app: &str) -> bool {
        self.count(app).is_some_and(|count| count > 0 && (0..count).all(|index| self.shots.contains_key(&(app.to_string(), index))))
    }

    /// Картинки значков известного приложения по порядку номеров; у неизвестного — пусто.
    pub fn shots_of(&self, app: &str) -> Vec<&Shot<P>> {
        if !self.known(app) {
            return Vec::new();
        }
        (0..self.count(app).unwrap_or(0)).filter_map(|index| self.shots.get(&(app.to_string(), index))).collect()
    }

    /// Сколько подряд номеров с нуля у приложения есть картинки.
    fn cached(&self, app: &str) -> usize {
        (0..).take_while(|index| self.shots.contains_key(&(app.to_string(), *index))).count()
    }

    /// Список ограничения раскрытой строки: все запущенные, кроме известных приложений панели.
    /// Приложение, которое было разрешено и у которого сейчас открыто меню или окно (`open`),
    /// остаётся разрешённым: спрятанное с открытым меню, оно может больше не открыть его.
    pub fn allowed_expanded(&self, running: &[String], panel: &[String], previous: &[String], open: &[String]) -> Vec<String> {
        running
            .iter()
            .filter(|app| {
                let hidden = panel.contains(app) && self.known(app);
                !hidden || (previous.contains(app) && open.contains(app))
            })
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// Два чтения с одним числом значков: оно становится правдой.
    fn settle(registry: &mut Registry<u8>, app: &str, pids: &[i32], count: usize) {
        registry.observe(app, pids, Some(count));
        registry.observe(app, pids, Some(count));
    }

    #[test]
    fn count_needs_two_equal_reads() {
        let mut registry = Registry::<u8>::default();
        registry.observe("docker", &[10], Some(1));
        assert_eq!(registry.count("docker"), None);
        registry.observe("docker", &[10], Some(2));
        assert_eq!(registry.count("docker"), None);
        registry.observe("docker", &[10], Some(2));
        assert_eq!(registry.count("docker"), Some(2));
    }

    #[test]
    fn app_without_items_is_not_known() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "drive", &[10], 0);
        assert!(!registry.known("drive"));
    }

    #[test]
    fn known_only_when_every_item_is_shot() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 2);
        registry.put("docker", 0, 1, 30.0, 0);
        assert!(!registry.known("docker"));
        registry.put("docker", 1, 2, 30.0, 0);
        assert!(registry.known("docker"));
        assert_eq!(registry.shots_of("docker").len(), 2);
    }

    #[test]
    fn silent_app_keeps_its_count() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "drive", &[10], 1);
        registry.put("drive", 0, 1, 32.0, 0);
        registry.observe("drive", &[10], None);
        assert!(registry.known("drive"));
    }

    #[test]
    fn restart_is_unknown_until_seen() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "drive", &[10], 1);
        registry.put("drive", 0, 1, 32.0, 0);
        registry.observe("drive", &[20], None);
        assert!(!registry.known("drive"));
    }

    #[test]
    fn restart_with_same_count_keeps_pictures() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 1);
        registry.put("docker", 0, 7, 45.0, 0);
        settle(&mut registry, "docker", &[20], 1);
        assert!(registry.known("docker"));
        assert_eq!(registry.shots_of("docker")[0].picture, 7);
    }

    #[test]
    fn new_count_wipes_pictures() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 1);
        registry.put("docker", 0, 7, 45.0, 0);
        settle(&mut registry, "docker", &[10], 2);
        assert!(!registry.known("docker"));
        assert!(registry.shot("docker", 0).is_none());
    }

    #[test]
    fn one_odd_read_changes_nothing() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 1);
        registry.put("docker", 0, 7, 45.0, 0);
        registry.observe("docker", &[10], Some(2));
        registry.observe("docker", &[10], Some(1));
        assert!(registry.known("docker"));
    }

    #[test]
    fn same_picture_is_not_a_change() {
        let mut registry = Registry::<u8>::default();
        assert!(registry.put("drive", 0, 1, 32.0, 7));
        assert!(registry.take_changed());
        assert!(!registry.put("drive", 0, 2, 32.0, 7));
        assert!(!registry.take_changed());
        assert!(registry.put("drive", 0, 3, 32.0, 8));
        assert!(registry.take_changed());
    }

    #[test]
    fn restored_picture_is_not_a_change() {
        let mut registry = Registry::<u8>::default();
        registry.restore("drive", 0, 1, 32.0, 7);
        assert!(!registry.take_changed());
        assert!(!registry.put("drive", 0, 2, 32.0, 7));
    }

    #[test]
    fn zero_items_keep_pictures() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 1);
        registry.put("docker", 0, 7, 45.0, 0);
        settle(&mut registry, "docker", &[10], 0);
        assert!(!registry.known("docker"));
        settle(&mut registry, "docker", &[10], 1);
        assert!(registry.known("docker"));
    }

    #[test]
    fn width_is_listed_for_reshoot_and_app_stays_known() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "clock", &[10], 1);
        registry.put("clock", 0, 1, 40.0, 0);
        assert_eq!(registry.widths(), vec![("clock#0".to_string(), 40.0)]);
        assert!(registry.known("clock"));
    }

    #[test]
    fn quit_app_is_forgotten_pictures_stay() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 1);
        registry.put("docker", 0, 7, 45.0, 0);
        registry.forget_missing(&apps(&["ollama"]));
        assert!(!registry.known("docker"));
        settle(&mut registry, "docker", &[20], 1);
        assert!(registry.known("docker"));
    }

    #[test]
    fn expanded_bar_hides_only_known_panel_apps() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 1);
        registry.put("docker", 0, 1, 45.0, 0);
        settle(&mut registry, "drive", &[11], 1);
        let running = apps(&["docker", "drive", "ollama"]);
        let panel = apps(&["docker", "drive"]);
        assert_eq!(registry.allowed_expanded(&running, &panel, &[], &[]), apps(&["drive", "ollama"]));
    }

    #[test]
    fn open_menu_keeps_app_allowed() {
        let mut registry = Registry::<u8>::default();
        settle(&mut registry, "docker", &[10], 1);
        registry.put("docker", 0, 1, 45.0, 0);
        let running = apps(&["docker"]);
        let panel = apps(&["docker"]);
        assert_eq!(registry.allowed_expanded(&running, &panel, &running, &running), running);
        assert!(registry.allowed_expanded(&running, &panel, &[], &running).is_empty());
    }
}
