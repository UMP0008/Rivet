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
    static ACCENT_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

pub fn install_accent_css(accent_rgb: Option<[u8; 3]>) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let [r, g, b] = accent_rgb.unwrap_or([245, 245, 247]);
    let css = format!(
        "
        @define-color rivet_accent rgb({r}, {g}, {b});
        .finder-search-wrap:focus-within {{ border-color: rgba({r}, {g}, {b}, 0.52); }}
        .finder-app-row:selected {{ background-color: rgba({r}, {g}, {b}, 0.20); border: 1px solid rgba({r}, {g}, {b}, 0.36); }}
        .wall-card-active {{ border: 2px solid rgb({r}, {g}, {b}); background-color: rgba({r}, {g}, {b}, 0.10); }}
        .wall-swatch-active {{ border: 2px solid #ffffff; }}
        "
    );

    ACCENT_PROVIDER.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let provider = borrow.get_or_insert_with(|| {
            let p = CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &display,
                &p,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
            p
        });
        provider.load_from_data(&css);
    });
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
