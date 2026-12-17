//! Настроечные числа поведения: геометрия строки меню, паузы, таймауты, допуски.
//! Размеры окон и отступы интерфейса живут в `ui_style` и рядом со своими окнами.

use std::time::Duration;

// Строка меню: ширины и допуски, pt.

/// Ширина узкого элемента строки: спейсер в показанном состоянии.
pub const NARROW_ITEM_WIDTH: f64 = 12.0;
/// Меньше этой ширины раздутый элемент заставляет macOS перемешивать строку.
pub const HIDING_WIDTH_MIN: f64 = 500.0;
/// Свёрнутый спейсер — такая доля ширины экрана: прячет всё левее себя без системной `»`.
pub const HIDDEN_WIDTH_SHARE: f64 = 0.4;
/// Ширина экрана, если macOS её не отдала.
pub const SCREEN_WIDTH_FALLBACK: f64 = 1728.0;
/// Высота полосы строки меню с запасом: мышь ниже неё считается ушедшей.
pub const MENU_BAR_STRIP: f64 = 40.0;

// Паузы и таймауты.

/// Задержка автосворачивания после ухода мыши из строки меню.
pub const COLLAPSE_DELAY: Duration = Duration::from_secs(3);

/// Интервал проверки, встали ли айтемы Nook на места после старта.
pub const PLACEMENT_CHECK_INTERVAL: Duration = Duration::from_millis(300);
/// Как часто сторож сверяет порядок элементов Nook.
pub const ORDER_CHECK_INTERVAL: Duration = Duration::from_millis(500);
/// Столько проверок подряд нарушение должно держаться, чтобы сторож сработал.
pub const ORDER_BAD_READS: u32 = 3;
/// После смены экранов сторож молчит столько: macOS заново раскладывает строку.
pub const SCREEN_SETTLE: Duration = Duration::from_secs(2);
/// Места по умолчанию, когда macOS не помнит своих: `<` крайний правый, `|` вплотную левее.
pub const ANCHOR_DEFAULT_PLACE: f64 = 0.0;
pub const SPACER_DEFAULT_PLACE: f64 = 1.0;
/// Максимум пересозданий одного элемента Nook, застрявшего неразмещённым.
pub const ITEM_MAX_RETRIES: u32 = 10;
/// После стольких безуспешных проверок пересоздаются оба айтема.
pub const PLACEMENT_ESCALATE_AFTER: u32 = 4;
/// Потолок проверок размещения.
pub const PLACEMENT_MAX_ATTEMPTS: u32 = 30;

/// Сколько ждать ответа приложения через Accessibility, с.
pub const AX_TIMEOUT: f32 = 0.1;
/// Насколько ячейка MenuBarAgent может разойтись с окном своего элемента, чтобы считаться им, pt.
pub const OWN_SLOT_TOLERANCE: f64 = 4.0;
/// Насколько ячейка MenuBarAgent может разойтись с местом, которое значок приложения сообщает сам, pt.
pub const APP_SLOT_TOLERANCE: f64 = 2.0;

/// Сколько ждать снимка участка экрана.
pub const SHOT_TIMEOUT: Duration = Duration::from_secs(2);

/// Опрос и таймауты окна, открытого кликом по копии.
pub const MENU_POLL: Duration = Duration::from_millis(50);

/// Сколько ждать, пока меню копии закроется само от клика по `<`, прежде чем слать Esc.
pub const SELF_CLOSE_TIMEOUT: Duration = Duration::from_millis(400);
/// Сколько ждать, пока меню копии закроется от Esc, прежде чем свернуть строку.
pub const ESCAPE_CLOSE_TIMEOUT: Duration = Duration::from_millis(400);
/// Сколько ждать, пока нажатие копии что-то откроет.
pub const PRESS_APPEAR_TIMEOUT: Duration = Duration::from_millis(800);
/// Пауза между нажатием и отпусканием настоящего клика по иконке.
pub const CLICK_HOLD: Duration = Duration::from_millis(15);
/// Пауза между переносом курсора на иконку и нажатием: строка успевает увидеть курсор.
pub const CLICK_SETTLE: Duration = Duration::from_millis(10);
/// Сколько настоящий клик ждёт, пока пользователь отпустит кнопку мыши.
pub const CLICK_RELEASE_TIMEOUT: Duration = Duration::from_millis(1000);
/// Сколько ждать, пока проявленная иконка нарисуется у `<`.
pub const REVEAL_TIMEOUT: Duration = Duration::from_millis(1500);
/// Опрос строки, пока проявленная иконка встаёт: кадр экрана.
pub const REVEAL_POLL: Duration = Duration::from_millis(16);
/// Сколько выделение значка может прийти раньше окна: дольше без окна — всплывающее окно.
pub const SELECTION_GRACE: Duration = Duration::from_millis(150);
pub const MENU_MAX_OPEN: Duration = Duration::from_secs(120);
/// Столько опросов подряд у приложения не должно быть окон меню, чтобы считать его закрытым.
pub const MENU_CLOSED_POLLS: u32 = 6;

// Панель.

/// Столько строка перекладывается после смены ширины элемента Nook.
pub const BAR_SETTLE: Duration = Duration::from_millis(350);
/// Через сколько после открытия панели сверять её значки: панель уже показана из кэша.
pub const PANEL_CHECK_DELAY: Duration = Duration::from_millis(500);
/// Значки за `»` без картинки снимаются не чаще этого: каждое нажатие `»` двигает строку.
pub const BEHIND_RETRY: Duration = Duration::from_secs(5);
/// Столько иконки выходят из-за `»` после её нажатия и уходят обратно.
pub const OVERFLOW_SETTLE: Duration = Duration::from_millis(600);
