use serde::{Deserialize, Serialize};

/// Placement rectangle in normalized [0..1] coordinates relative to the character's logical canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl LayerRect {
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
}

/// Eye socket metadata in normalized [0..1] coordinates of the character's logical canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EyeSocket {
    /// Center of the eye socket (where the iris rests when looking straight ahead).
    pub cx: f64,
    pub cy: f64,
    /// Elliptical clip radii for the sclera mask so irises stay cleanly inside the eye.
    pub rx: f64,
    pub ry: f64,
    /// Maximum cursor-tracking travel in normalized canvas units.
    pub max_dx: f64,
    pub max_dy: f64,
    /// Iris radius in normalized canvas units (used by procedural fallback or iris layer sizing).
    pub iris_r: f64,
}

/// Anchor points and layer placements for the layered character compositor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CharacterRig {
    /// Logical width/height aspect of the character artwork (rendered to fit inside the widget).
    pub source_w: f64,
    pub source_h: f64,
    /// Normalized bottom-center anchor for breathing scale & ground shadow.
    pub seat_x: f64,
    pub seat_y: f64,
    /// Normalized neck/head pivot for subtle head bob, tilt, and cursor parallax.
    pub head_pivot_x: f64,
    pub head_pivot_y: f64,
    /// Normalized crown/nape pivot for back-hair sway.
    pub back_hair_pivot_x: f64,
    pub back_hair_pivot_y: f64,
    /// Normalized eye center used for computing global cursor-tracking angle.
    pub look_anchor_x: f64,
    pub look_anchor_y: f64,
    /// Left and right eye sockets for live cursor-following irises.
    pub left_eye: EyeSocket,
    pub right_eye: EyeSocket,
    /// Bounding rect where cropped facial expression overlays are composited in head space.
    pub face_overlay: LayerRect,
    /// Normalized anchor for the speech bubble bottom-center.
    pub speech_anchor_x: f64,
    pub speech_anchor_y: f64,
}

impl Default for CharacterRig {
    fn default() -> Self {
        Self {
            source_w: 512.0,
            source_h: 512.0,
            seat_x: 0.50,
            seat_y: 0.94,
            head_pivot_x: 0.49,
            head_pivot_y: 0.36,
            back_hair_pivot_x: 0.49,
            back_hair_pivot_y: 0.24,
            look_anchor_x: 0.49,
            look_anchor_y: 0.29,
            left_eye: EyeSocket {
                cx: 0.445,
                cy: 0.292,
                rx: 0.028,
                ry: 0.018,
                max_dx: 0.011,
                max_dy: 0.007,
                iris_r: 0.015,
            },
            right_eye: EyeSocket {
                cx: 0.525,
                cy: 0.278,
                rx: 0.028,
                ry: 0.018,
                max_dx: 0.011,
                max_dy: 0.007,
                iris_r: 0.015,
            },
            face_overlay: LayerRect::FULL,
            speech_anchor_x: 0.50,
            speech_anchor_y: 0.08,
        }
    }
}

impl CharacterRig {
    /// Clamps normalized look vector `(-1..1)` into pixel offsets for an eye socket.
    pub fn eye_offset_px(
        socket: &EyeSocket,
        look_x: f64,
        look_y: f64,
        draw_w: f64,
        draw_h: f64,
    ) -> (f64, f64) {
        let lx = look_x.clamp(-1.0, 1.0);
        let ly = look_y.clamp(-1.0, 1.0);
        (lx * socket.max_dx * draw_w, ly * socket.max_dy * draw_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eye_offset_clamps_to_socket_bounds() {
        let rig = CharacterRig::default();
        let (dx, dy) = CharacterRig::eye_offset_px(&rig.left_eye, 5.0, -3.0, 240.0, 240.0);
        assert!((dx - rig.left_eye.max_dx * 240.0).abs() < 1e-6);
        assert!((dy + rig.left_eye.max_dy * 240.0).abs() < 1e-6);
    }

    #[test]
    fn rig_roundtrips_json() {
        let rig = CharacterRig::default();
        let json = serde_json::to_string(&rig).unwrap();
        let decoded: CharacterRig = serde_json::from_str(&json).unwrap();
        assert_eq!(rig, decoded);
    }
}
