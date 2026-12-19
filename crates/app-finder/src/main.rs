use dots_app_finder::AppFinderSurface;
use dots_core::config::DotsConfig;
use dots_ui::fluid_surface::BackdropCatcher;
use dots_ui::tokens::install_base_css;
use gtk::glib;
use gtk::prelude::*;
use gtk::Application;
use std::cell::RefCell;
use std::rc::Rc;

const APP_ID: &str = "dev.dots.ApplicationFinder";

fn main() -> glib::ExitCode {
    let application = Application::builder().application_id(APP_ID).build();
    let surface: Rc<RefCell<Option<AppFinderSurface>>> = Rc::new(RefCell::new(None));

    application.connect_activate(move |app| {
        if let Some(existing) = surface.borrow().as_ref() {
            existing.toggle(None);
            return;
        }
        let _hold = Box::leak(Box::new(app.hold()));
        let cfg = Rc::new(RefCell::new(DotsConfig::load()));
        install_base_css(cfg.borrow().high_contrast);
        let backdrop = BackdropCatcher::new(app);
        let finder = AppFinderSurface::mount(app, cfg, backdrop);
        finder.toggle(None);
        *surface.borrow_mut() = Some(finder);
    });

    application.run()
}
