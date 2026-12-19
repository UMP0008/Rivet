use gtk::CssProvider;

const BASE_CSS: &str = include_str!("tokens.css");
const HIGH_CONTRAST_CSS: &str = "
.finder-search { border: 2px solid #ffffff; background-color: #000000; color: #ffffff; }
.finder-app-row:selected { background-color: #ffffff; color: #000000; }
.finder-section-label { color: #d0d0d8; }
";

pub fn install_base_css(high_contrast: bool) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let provider = CssProvider::new();
    if high_contrast {
        provider.load_from_data(&format!("{BASE_CSS}\n{HIGH_CONTRAST_CSS}"));
    } else {
        provider.load_from_data(BASE_CSS);
    }
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}
