use gtk::CssProvider;
use std::cell::RefCell;

const BASE_CSS: &str = include_str!("tokens.css");
const HIGH_CONTRAST_CSS: &str = "
.finder-search { border: 2px solid #ffffff; background-color: #000000; color: #ffffff; }
.finder-app-row:selected { background-color: #ffffff; color: #000000; }
.finder-section-label { color: #d0d0d8; }
";

thread_local! {
    static BASE_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

pub fn install_base_css(high_contrast: bool) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let css_data = if high_contrast {
        format!("{BASE_CSS}\n{HIGH_CONTRAST_CSS}")
    } else {
        BASE_CSS.to_string()
    };

    BASE_PROVIDER.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let provider = borrow.get_or_insert_with(|| {
            let p = CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &display,
                &p,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            p
        });
        provider.load_from_data(&css_data);
    });
}
