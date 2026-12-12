//! Nook — пряталка лишних иконок в строке меню macOS 27.
//!
//! Свёрнутая строка прячет всё левее `<`. Иконки панели показывает своя панель под строкой.
//! Места своих элементов строки помнит macOS.

mod agent;
mod menu_tap;
mod auto_collapse;
mod bar;
mod capture;
mod layout;
mod shroud;
mod controller;
mod logging;
mod login;
mod menu;
mod mouse;
mod onboarding;
mod panel;
mod registry;
mod icon_cache;
mod editor;
mod permissions;
mod settings;
mod status_bar;
mod strings;
mod mask;
mod timer;
mod windows;
mod tuning;
mod visibility;
mod ui_style;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate};

use crate::controller::Controller;

fn main() {
    logging::init();

    let mtm = MainThreadMarker::new().expect("main должен идти на главном потоке");
    let app = NSApplication::sharedApplication(mtm);

    // Accessory: приложение-агент без иконки в Dock, живёт только в строке меню.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    // Контроллер удерживается до конца программы — он владелец айтемов и делегат.
    let controller: Retained<Controller> = Controller::new(mtm);
    let delegate = ProtocolObject::<dyn NSApplicationDelegate>::from_ref(&*controller);
    app.setDelegate(Some(delegate));

    app.run();
}
