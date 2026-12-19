mod desktop;
mod fluid;
mod state;
mod ui;

use gtk::Application;
use gtk::glib;
use gtk::prelude::*;

const APP_ID: &str = "dev.dots.ApplicationFinder";

fn main() -> glib::ExitCode {
    let application = Application::builder().application_id(APP_ID).build();
    application.connect_activate(ui::build_ui);
    application.run()
}
