use crate::rig::CharacterRig;
use gtk::cairo::{Context, Format, ImageSurface, Operator};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::gio::MemoryInputStream;
use gtk::glib::Bytes;
use gtk::prelude::GdkCairoContextExt;
use std::path::{Path, PathBuf};

const EMBEDDED_RIG_JSON: &str = include_str!("../../../assets/companion/rivet/rig.json");
const EMBEDDED_BACK_HAIR: &[u8] = include_bytes!("../../../assets/companion/rivet/back_hair.png");
const EMBEDDED_BODY: &[u8] = include_bytes!("../../../assets/companion/rivet/body.png");
const EMBEDDED_IRIS_LEFT: &[u8] = include_bytes!("../../../assets/companion/rivet/iris_left.png");
const EMBEDDED_IRIS_RIGHT: &[u8] = include_bytes!("../../../assets/companion/rivet/iris_right.png");
const EMBEDDED_EXPR_BLINK_HALF: &[u8] =
    include_bytes!("../../../assets/companion/rivet/expr_blink_half.png");
const EMBEDDED_EXPR_BLINK: &[u8] =
    include_bytes!("../../../assets/companion/rivet/expr_blink_closed.png");
const EMBEDDED_EXPR_HAPPY: &[u8] = include_bytes!("../../../assets/companion/rivet/expr_happy.png");
const EMBEDDED_EXPR_CURIOUS: &[u8] =
    include_bytes!("../../../assets/companion/rivet/expr_curious.png");
const EMBEDDED_EXPR_SHY: &[u8] = include_bytes!("../../../assets/companion/rivet/expr_shy.png");
const EMBEDDED_EXPR_SURPRISED: &[u8] =
    include_bytes!("../../../assets/companion/rivet/expr_surprised.png");
const EMBEDDED_EXPR_ANGRY: &[u8] =
    include_bytes!("../../../assets/companion/rivet/expr_angry.png");
const EMBEDDED_EXPR_SLEEPY: &[u8] =
    include_bytes!("../../../assets/companion/rivet/expr_sleepy.png");
const EMBEDDED_EXPR_VIBING: &[u8] =
    include_bytes!("../../../assets/companion/rivet/expr_vibing.png");

/// Pre-decoded transparent PNG layers for the Rivet desktop companion.
/// Decoded once at mount time into native Cairo `ARgb32` surfaces (zero per-frame PNG decoding).
pub struct CompanionAssets {
    pub rig: CharacterRig,
    /// Flowing lower/outer back hair behind the shoulders (independent gentle sway).
    pub back_hair: Option<ImageSurface>,
    /// Main torso / streetwear outfit / Rivet oversized jacket / seated legs.
    pub body: Option<ImageSurface>,
    /// Optional separate head + front-hair layer (if an override pack splits head from body).
    pub head: Option<ImageSurface>,
    /// Optional separate front bangs layer (if an override pack splits front hair).
    pub front_hair: Option<ImageSurface>,
    /// Cropped left & right iris layers for crisp cursor-following eyes.
    pub iris_left: Option<ImageSurface>,
    pub iris_right: Option<ImageSurface>,
    /// Expression overlays composited in head-local space.
    pub expr_blink_half: Option<ImageSurface>,
    pub expr_blink_closed: Option<ImageSurface>,
    pub expr_happy: Option<ImageSurface>,
    pub expr_curious: Option<ImageSurface>,
    pub expr_shy: Option<ImageSurface>,
    pub expr_surprised: Option<ImageSurface>,
    pub expr_angry: Option<ImageSurface>,
    pub expr_sleepy: Option<ImageSurface>,
    pub expr_vibing: Option<ImageSurface>,
}

impl CompanionAssets {
    /// Returns true if at least the primary character raster layer is available.
    pub fn has_raster_character(&self) -> bool {
        self.body.is_some()
    }

    /// Loads assets from `$XDG_DATA_HOME/rivet/companion/rivet/` if present,
    /// falling back to embedded default assets.
    pub fn load() -> Self {
        let dir = override_dir().filter(|p| p.is_dir());

        let rig = dir
            .as_deref()
            .and_then(|d| std::fs::read_to_string(d.join("rig.json")).ok())
            .and_then(|s| serde_json::from_str::<CharacterRig>(&s).ok())
            .or_else(|| serde_json::from_str::<CharacterRig>(EMBEDDED_RIG_JSON).ok())
            .unwrap_or_default();

        let load_layer = |name: &str, embedded: Option<&[u8]>| -> Option<ImageSurface> {
            if let Some(ref d) = dir
                && let Some(surf) = decode_png_file(&d.join(name))
            {
                return Some(surf);
            }
            embedded.and_then(decode_png_bytes)
        };

        Self {
            rig,
            back_hair: load_layer("back_hair.png", Some(EMBEDDED_BACK_HAIR)),
            body: load_layer("body.png", Some(EMBEDDED_BODY)),
            head: load_layer("head.png", None),
            front_hair: load_layer("front_hair.png", None),
            iris_left: load_layer("iris_left.png", Some(EMBEDDED_IRIS_LEFT)),
            iris_right: load_layer("iris_right.png", Some(EMBEDDED_IRIS_RIGHT)),
            expr_blink_half: load_layer("expr_blink_half.png", Some(EMBEDDED_EXPR_BLINK_HALF)),
            expr_blink_closed: load_layer("expr_blink_closed.png", Some(EMBEDDED_EXPR_BLINK)),
            expr_happy: load_layer("expr_happy.png", Some(EMBEDDED_EXPR_HAPPY)),
            expr_curious: load_layer("expr_curious.png", Some(EMBEDDED_EXPR_CURIOUS)),
            expr_shy: load_layer("expr_shy.png", Some(EMBEDDED_EXPR_SHY)),
            expr_surprised: load_layer("expr_surprised.png", Some(EMBEDDED_EXPR_SURPRISED)),
            expr_angry: load_layer("expr_angry.png", Some(EMBEDDED_EXPR_ANGRY)),
            expr_sleepy: load_layer("expr_sleepy.png", Some(EMBEDDED_EXPR_SLEEPY)),
            expr_vibing: load_layer("expr_vibing.png", Some(EMBEDDED_EXPR_VIBING)),
        }
    }
}

fn override_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("rivet").join("companion").join("rivet"))
}

fn decode_png_file(path: &Path) -> Option<ImageSurface> {
    let bytes = std::fs::read(path).ok()?;
    decode_png_bytes(&bytes)
}

pub(crate) fn decode_png_bytes(bytes: &[u8]) -> Option<ImageSurface> {
    let stream = MemoryInputStream::from_bytes(&Bytes::from(bytes));
    let pb = Pixbuf::from_stream(&stream, gtk::gio::Cancellable::NONE).ok()?;
    let surf = ImageSurface::create(Format::ARgb32, pb.width(), pb.height()).ok()?;
    let cr = Context::new(&surf).ok()?;
    cr.set_operator(Operator::Source);
    cr.set_source_pixbuf(&pb, 0.0, 0.0);
    cr.paint().ok()?;
    Some(surf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_rig_and_layers_decode_cleanly() {
        let rig: CharacterRig =
            serde_json::from_str(EMBEDDED_RIG_JSON).expect("embedded rig.json must be valid");
        assert_eq!(rig.source_w, 512.0);
        assert_eq!(rig.source_h, 512.0);

        let body = decode_png_bytes(EMBEDDED_BODY).expect("body.png must decode");
        assert_eq!((body.width(), body.height()), (512, 512));

        let back_hair = decode_png_bytes(EMBEDDED_BACK_HAIR).expect("back_hair.png must decode");
        assert_eq!((back_hair.width(), back_hair.height()), (512, 512));

        let iris_l = decode_png_bytes(EMBEDDED_IRIS_LEFT).expect("iris_left.png must decode");
        let iris_r = decode_png_bytes(EMBEDDED_IRIS_RIGHT).expect("iris_right.png must decode");
        assert_eq!((iris_l.width(), iris_l.height()), (32, 32));
        assert_eq!((iris_r.width(), iris_r.height()), (32, 32));

        for (label, bytes) in [
            ("blink_half", EMBEDDED_EXPR_BLINK_HALF),
            ("blink", EMBEDDED_EXPR_BLINK),
            ("happy", EMBEDDED_EXPR_HAPPY),
            ("curious", EMBEDDED_EXPR_CURIOUS),
            ("shy", EMBEDDED_EXPR_SHY),
            ("surprised", EMBEDDED_EXPR_SURPRISED),
            ("angry", EMBEDDED_EXPR_ANGRY),
            ("sleepy", EMBEDDED_EXPR_SLEEPY),
            ("vibing", EMBEDDED_EXPR_VIBING),
        ] {
            let s = decode_png_bytes(bytes).unwrap_or_else(|| panic!("{label} PNG must decode"));
            assert!(s.width() > 0 && s.height() > 0);
        }
    }
}
