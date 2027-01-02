//! Borderless Snell's Law Hollow Liquid Glass renderer.
//!
//! Models a floating hollow drop of clear liquid glass:
//! - Zero painted white borders (all edge definition comes from refraction, depth, and Fresnel).
//! - Hollow interior produces slight continuous optical displacement via Snell's Law.
//! - Front curved border bends light strongly using exact Snell's Law ($n_0 \sin\theta_1 = n(\lambda)\sin\theta_2$)
//!   with Cauchy RGB dispersion (`ior - 0.018`, `ior`, `ior + 0.024`).
//! - Curved refraction border width scales directly with `thickness_px`.

use gtk::cairo;

/// Raw BGRA pixel buffer (Cairo `Format::ARgb32` layout) sampled during refraction.
pub struct BgPixelBuffer {
    pub w: i32,
    pub h: i32,
    pub stride: i32,
    pub data: Vec<u8>,
}

/// Decodes `path` directly at cover-fit dimensions for `(target_w, target_h)` using header-only
/// `Pixbuf::file_info` + `Pixbuf::from_file_at_scale`, avoiding full 4K/5K RGBA decode spikes.
pub fn load_cover_scaled_pixbuf(
    path: &std::path::Path,
    target_w: i32,
    target_h: i32,
) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    if !path.is_file() || target_w <= 0 || target_h <= 0 {
        return None;
    }
    if let Some((_, iw, ih)) = gtk::gdk_pixbuf::Pixbuf::file_info(path)
        && iw > 0
        && ih > 0
    {
        let src_w = iw as f64;
        let src_h = ih as f64;
        let scale = (target_w as f64 / src_w).max(target_h as f64 / src_h);
        let draw_w = (src_w * scale).round().max(1.0) as i32;
        let draw_h = (src_h * scale).round().max(1.0) as i32;
        if let Ok(pb) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, draw_w, draw_h, false) {
            return Some(pb);
        }
    }
    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let src_w = pb.width().max(1) as f64;
    let src_h = pb.height().max(1) as f64;
    let scale = (target_w as f64 / src_w).max(target_h as f64 / src_h);
    let draw_w = (src_w * scale).round().max(1.0) as i32;
    let draw_h = (src_h * scale).round().max(1.0) as i32;
    pb.scale_simple(draw_w, draw_h, gtk::gdk_pixbuf::InterpType::Bilinear)
}

impl BgPixelBuffer {
    /// Copies pixels out of an ARgb32 Cairo image surface into a reusable `BgPixelBuffer`.
    pub fn from_image_surface(surf: &mut cairo::ImageSurface) -> Option<Self> {
        surf.flush();
        let w = surf.width();
        let h = surf.height();
        let stride = surf.stride();
        let data = surf.data().ok()?.to_vec();
        Some(Self { w, h, stride, data })
    }

    /// Loads `path` cover-fitted to `(screen_w, screen_h)` and extracts the sub-region
    /// `(region_x, region_y, region_w, region_h)` in screen coordinates.
    pub fn from_wallpaper_region(
        path: &std::path::Path,
        screen_w: i32,
        screen_h: i32,
        region_x: i32,
        region_y: i32,
        region_w: i32,
        region_h: i32,
    ) -> Option<Self> {
        if !path.is_file() || screen_w <= 0 || screen_h <= 0 || region_w <= 0 || region_h <= 0 {
            return None;
        }
        let scaled = load_cover_scaled_pixbuf(path, screen_w, screen_h)?;
        let draw_w = scaled.width();
        let draw_h = scaled.height();

        let mut surf =
            cairo::ImageSurface::create(cairo::Format::ARgb32, region_w, region_h).ok()?;
        {
            let cr = cairo::Context::new(&surf).ok()?;
            let ox = ((screen_w as f64 - draw_w as f64) * 0.5).floor() - region_x as f64;
            let oy = ((screen_h as f64 - draw_h as f64) * 0.5).floor() - region_y as f64;
            gtk::gdk::prelude::GdkCairoContextExt::set_source_pixbuf(&cr, &scaled, ox, oy);
            let _ = cr.paint();
        }
        Self::from_image_surface(&mut surf)
    }

    #[inline]
    pub fn sample_bilinear(&self, fx: f64, fy: f64) -> (f64, f64, f64) {
        let max_x = (self.w - 1).max(0) as f64;
        let max_y = (self.h - 1).max(0) as f64;
        let x = fx.clamp(0.0, max_x);
        let y = fy.clamp(0.0, max_y);
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let tx = x - x0 as f64;
        let ty = y - y0 as f64;

        let at = |px: i32, py: i32| -> (f64, f64, f64) {
            let idx = (py as usize) * (self.stride as usize) + (px as usize) * 4;
            if idx + 2 < self.data.len() {
                (
                    self.data[idx + 2] as f64 / 255.0,
                    self.data[idx + 1] as f64 / 255.0,
                    self.data[idx] as f64 / 255.0,
                )
            } else {
                (0.0, 0.0, 0.0)
            }
        };

        let c00 = at(x0, y0);
        let c10 = at(x1, y0);
        let c01 = at(x0, y1);
        let c11 = at(x1, y1);
        let r0 = c00.0 + (c10.0 - c00.0) * tx;
        let g0 = c00.1 + (c10.1 - c00.1) * tx;
        let b0 = c00.2 + (c10.2 - c00.2) * tx;
        let r1 = c01.0 + (c11.0 - c01.0) * tx;
        let g1 = c01.1 + (c11.1 - c01.1) * tx;
        let b1 = c01.2 + (c11.2 - c01.2) * tx;
        (
            r0 + (r1 - r0) * ty,
            g0 + (g1 - g0) * ty,
            b0 + (b1 - b0) * ty,
        )
    }
}

/// An inner luminous element sitting inside a hollow liquid glass drop whose color travels
/// outward via internal reflection (TIR) and lights up the curved glass borders it hits.
#[derive(Clone, Copy, Debug)]
pub struct InnerLight {
    /// Local X coordinate within the pill (`0.0..=w`).
    pub x: f64,
    /// Local Y coordinate within the pill (`0.0..=h`).
    pub y: f64,
    /// Effective emitter radius in pixels.
    pub radius: f64,
    /// Linear-ish RGB color in `0.0..=1.0`.
    pub r: f64,
    pub g: f64,
    pub b: f64,
    /// Relative light intensity multiplier.
    pub intensity: f64,
}

/// Physical parameters for a hollow drop of clear liquid glass.
#[derive(Clone, Copy, Debug)]
pub struct HollowGlassParams {
    /// Curved glass shell thickness in pixels; directly controls border refraction width.
    pub thickness_px: f64,
    /// Base refractive index (e.g. `1.50` for optical glass, `1.333` for water).
    pub ior: f64,
    /// Vertical lift height above the underlying surface in pixels.
    pub lift_px: f64,
    /// Multiplier on Snell's Law lateral displacement.
    pub refraction_scale: f64,
    /// Multiplier on physical Schlick Fresnel grazing reflection.
    pub fresnel_scale: f64,
    /// Multiplier on Total Internal Reflection (TIR) inner-light border illumination.
    pub inner_light_strength: f64,
}

impl Default for HollowGlassParams {
    fn default() -> Self {
        Self {
            thickness_px: 24.0,
            ior: 1.50,
            lift_px: 14.0,
            refraction_scale: 1.0,
            fresnel_scale: 1.0,
            inner_light_strength: 1.0,
        }
    }
}

/// Total Internal Reflection (TIR) coupling along the curved meniscus based on critical angle
/// `sin(theta_c) = 1 / ior`. Returns `0.0` in the hollow flat body and ramps smoothly toward
/// `1.0` as the curved glass surface approaches grazing incidence.
#[inline]
pub fn compute_tir_coupling(sin_t1: f64, ior: f64) -> f64 {
    let sin_c = (1.0 / ior.max(1.05)).clamp(0.2, 0.95);
    smoothstep(sin_c * 0.58, (sin_c * 1.38).min(0.96), sin_t1)
}

/// Exact Snell's Law lateral ray displacement through an interface with refractive index `ior`
/// (`n0 = 1.0`, `sin(t2) = sin(t1) / ior`, deviation `delta = t1 - t2`, offset `path_len * tan(delta)`).
#[inline]
pub fn snell_lateral_displacement(sin_t1: f64, ior: f64, path_len: f64) -> f64 {
    let s1 = sin_t1.clamp(0.0, 0.996);
    let c1 = (1.0 - s1 * s1).max(1e-6).sqrt();
    let s2 = (s1 / ior.max(1.01)).clamp(0.0, 0.999);
    let c2 = (1.0 - s2 * s2).max(1e-6).sqrt();
    let sin_d = (s1 * c2 - c1 * s2).max(0.0);
    let cos_d = (c1 * c2 + s1 * s2).max(1e-6);
    path_len * (sin_d / cos_d)
}

/// Exact Schlick Fresnel approximation for air-to-glass reflection.
#[inline]
pub fn schlick_fresnel(cos_t1: f64, ior: f64) -> f64 {
    let r0 = ((ior - 1.0) / (ior + 1.0)).powi(2);
    let m = (1.0 - cos_t1.clamp(0.0, 1.0)).powi(5);
    r0 + (1.0 - r0) * m
}

#[inline]
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn rounded_box_sdf(p_x: f64, p_y: f64, half_w: f64, half_h: f64, rad: f64) -> f64 {
    let qx = p_x.abs() - half_w + rad;
    let qy = p_y.abs() - half_h + rad;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    qx.max(qy).min(0.0) + (ox * ox + oy * oy).sqrt() - rad
}

#[inline]
fn rounded_box_normal(p_x: f64, p_y: f64, half_w: f64, half_h: f64, rad: f64) -> (f64, f64) {
    let qx = p_x.abs() - half_w + rad;
    let qy = p_y.abs() - half_h + rad;
    let sx = if p_x < 0.0 { -1.0 } else { 1.0 };
    let sy = if p_y < 0.0 { -1.0 } else { 1.0 };
    let (gx, gy) = if qx > 0.0 || qy > 0.0 {
        let ox = qx.max(0.0);
        let oy = qy.max(0.0);
        let len = (ox * ox + oy * oy).sqrt().max(1e-6);
        (ox / len, oy / len)
    } else if qx > qy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    (gx * sx, gy * sy)
}

/// Evaluates the Snell's Law ray displacement `(dx, dy)` and incidence `cos(theta_1)` for a point
/// inside a hollow drop centered at `(0, 0)` with half-extents `(half_w, half_h)`.
///
/// - In the hollow interior (`edge_dist >= border_w`), the thin curved dome produces gentle
///   displacement so the background looks subtly shifted through clear glass.
/// - Along the curved front border (`0 <= edge_dist < border_w`, where `border_w` tracks
///   `params.thickness_px`), surface inclination sweeps toward grazing angle and bends rays
///   sharply via Snell's Law.
#[inline]
pub fn evaluate_hollow_drop_offset(
    p_x: f64,
    p_y: f64,
    half_w: f64,
    half_h: f64,
    rad: f64,
    params: &HollowGlassParams,
    channel_ior: f64,
) -> (f64, f64, f64) {
    let min_half = half_w.min(half_h).max(1.0);
    let border_w = params.thickness_px.clamp(3.0, min_half * 0.78);
    let d = rounded_box_sdf(p_x, p_y, half_w, half_h, rad);
    let edge_dist = (-d).max(0.0);
    let (nx, ny) = rounded_box_normal(p_x, p_y, half_w, half_h, rad);

    // 1. Hollow body gentle optical dome displacement (never flat zero).
    let bx = p_x / half_w.max(1.0);
    let by = p_y / half_h.max(1.0);
    let b_len = (bx * bx + by * by).sqrt().min(1.0);
    let sin_body = b_len * 0.145;
    let body_path = params.thickness_px.max(1.0) * 0.42 + params.lift_px.max(0.0) * 0.25;
    let disp_body =
        snell_lateral_displacement(sin_body, channel_ior, body_path) * params.refraction_scale;
    let (bdx, bdy) = if b_len > 1e-5 {
        ((bx / b_len) * disp_body, (by / b_len) * disp_body)
    } else {
        (0.0, 0.0)
    };

    if edge_dist >= border_w {
        let cos_t1 = (1.0 - sin_body * sin_body).max(0.0).sqrt();
        return (bdx, bdy, cos_t1);
    }

    // 2. Curved front border meniscus governed by shell thickness `border_w`.
    let u = (1.0 - edge_dist / border_w).clamp(0.0, 1.0);
    let u_smooth = u * u * (3.0 - 2.0 * u);
    let sin_rim = u_smooth.powf(0.75) * 0.965;
    let z_u = border_w * (1.0 - (u * 0.965).powi(2)).max(0.0).sqrt();
    let disp_rim = snell_lateral_displacement(sin_rim, channel_ior, z_u + params.lift_px.max(0.0))
        * params.refraction_scale;

    let sin_eff = sin_body * (1.0 - u) + sin_rim * u;
    let cos_t1 = (1.0 - sin_eff * sin_eff).max(0.0).sqrt();
    let dx = bdx * (1.0 - u) + nx * disp_rim;
    let dy = bdy * (1.0 - u) + ny * disp_rim;
    (dx, dy, cos_t1)
}

/// Renders a borderless floating hollow drop of clear liquid glass using exact Snell's Law,
/// Cauchy RGB dispersion, 4x RGSS MSAA edge coverage, internal border depth, and subtle Schlick
/// Fresnel grazing reflection (zero painted white border lines).
#[allow(clippy::too_many_arguments)]
pub fn draw_hollow_liquid_glass_pill(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    bg: Option<&BgPixelBuffer>,
    alpha: f64,
    is_error: bool,
    params: &HollowGlassParams,
) {
    draw_hollow_liquid_glass_pill_with_lights(cr, x, y, w, h, r, bg, alpha, is_error, params, &[]);
}

/// Same physical hollow liquid glass renderer with explicit `InnerLight` emitters whose color
/// pipes outward via Total Internal Reflection (TIR) and illuminates the curved glass borders
/// they hit from inside, alongside transmitted backdrop light sampled radially inward.
#[allow(clippy::too_many_arguments)]
pub fn draw_hollow_liquid_glass_pill_with_lights(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    bg: Option<&BgPixelBuffer>,
    alpha: f64,
    is_error: bool,
    params: &HollowGlassParams,
    inner_lights: &[InnerLight],
) {
    draw_hollow_liquid_glass_pill_impl(
        cr,
        x,
        y,
        w,
        h,
        r,
        bg,
        (0.14, 0.16, 0.21),
        alpha,
        is_error,
        params,
        inner_lights,
    );
}

/// Renders a borderless floating Liquid Glass tile with a specified optical core tint (`base_rgb`)
/// for solid/AMOLED surfaces where no wallpaper pixel buffer is needed underneath, while preserving
/// exact curved-meniscus Schlick Fresnel rims, 4x RGSS MSAA edges, and TIR `InnerLight` piping.
#[allow(clippy::too_many_arguments)]
pub fn draw_tinted_liquid_glass_pill(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    base_rgb: (f64, f64, f64),
    alpha: f64,
    params: &HollowGlassParams,
    inner_lights: &[InnerLight],
) {
    draw_hollow_liquid_glass_pill_impl(
        cr,
        x,
        y,
        w,
        h,
        r,
        None,
        base_rgb,
        alpha,
        false,
        params,
        inner_lights,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_hollow_liquid_glass_pill_impl(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    bg: Option<&BgPixelBuffer>,
    base_rgb: (f64, f64, f64),
    alpha: f64,
    is_error: bool,
    params: &HollowGlassParams,
    inner_lights: &[InnerLight],
) {
    if w <= 2.0 || h <= 2.0 || alpha <= 0.005 {
        return;
    }

    let sh_pad = 10_i32;
    let pad_f = sh_pad as f64;
    let iw = w.ceil() as i32;
    let ih = h.ceil() as i32;
    let surf_w = iw + sh_pad * 2;
    let surf_h = ih + sh_pad * 2;

    if let Ok(mut glass) = cairo::ImageSurface::create(cairo::Format::ARgb32, surf_w, surf_h) {
        let half_w = w * 0.5;
        let half_h = h * 0.5;
        let min_half = half_w.min(half_h).max(1.0);
        let rad = r.clamp(0.0, min_half);
        let border_w = params.thickness_px.clamp(3.0, min_half * 0.78);
        let ior_base = params.ior.max(1.05);
        let ior_r = (ior_base - 0.018).max(1.02);
        let ior_g = ior_base;
        let ior_b = ior_base + 0.024;
        let fresnel_scale = params.fresnel_scale.clamp(0.0, 2.0);
        let inner_strength = params.inner_light_strength.clamp(0.0, 2.5);

        let l1_len = (0.58_f64 * 0.58 + 0.81 * 0.81).sqrt();
        let l1x = -0.58 / l1_len;
        let l1y = -0.81 / l1_len;
        let l2_len = (0.55_f64 * 0.55 + 0.83 * 0.83).sqrt();
        let l2x = 0.55 / l2_len;
        let l2y = 0.83 / l2_len;

        let (tint_r, tint_g, tint_b) = if is_error {
            (1.0, 0.36, 0.32)
        } else {
            (1.0, 1.0, 1.0)
        };

        let stride = glass.stride() as usize;
        if let Ok(mut data) = glass.data() {
            for py in 0..surf_h {
                let fy = py as f64 + 0.5 - pad_f;
                let p_y = fy - half_h;
                let row_off = (py as usize) * stride;

                for px in 0..surf_w {
                    let fx = px as f64 + 0.5 - pad_f;
                    let p_x = fx - half_w;

                    let d = rounded_box_sdf(p_x, p_y, half_w, half_h, rad);
                    let mut mask = 0.0;
                    for &(ox, oy) in &[
                        (-0.125, -0.375),
                        (0.375, -0.125),
                        (-0.375, 0.125),
                        (0.125, 0.375),
                    ] {
                        let ds = rounded_box_sdf(p_x + ox, p_y + oy, half_w, half_h, rad);
                        mask += 0.25 * smoothstep(0.65, -0.65, ds);
                    }

                    let idx = row_off + (px as usize) * 4;
                    if mask <= 0.001 {
                        continue;
                    }

                    let edge_dist = (-d).max(0.0);
                    let (nx, ny) = rounded_box_normal(p_x, p_y, half_w, half_h, rad);
                    let wx = x + fx;
                    let wy = y + fy;

                    let (mut cr_v, mut cg_v, mut cb_v, cos_t1) = if let Some(buf) = bg {
                        if edge_dist < border_w {
                            // 3-tap radial supersampling along the curved meniscus prevents aliasing.
                            let mut r_acc = 0.0;
                            let mut g_acc = 0.0;
                            let mut b_acc = 0.0;
                            let mut cos_mid = 1.0;
                            for &(off, wt) in &[(-0.45, 0.25), (0.0, 0.50), (0.45, 0.25)] {
                                let sx = p_x + nx * off;
                                let sy = p_y + ny * off;
                                let (dx_r, dy_r, _) = evaluate_hollow_drop_offset(
                                    sx, sy, half_w, half_h, rad, params, ior_r,
                                );
                                let (dx_g, dy_g, c_g) = evaluate_hollow_drop_offset(
                                    sx, sy, half_w, half_h, rad, params, ior_g,
                                );
                                let (dx_b, dy_b, _) = evaluate_hollow_drop_offset(
                                    sx, sy, half_w, half_h, rad, params, ior_b,
                                );
                                r_acc += wt * buf.sample_bilinear(wx - dx_r, wy - dy_r).0;
                                g_acc += wt * buf.sample_bilinear(wx - dx_g, wy - dy_g).1;
                                b_acc += wt * buf.sample_bilinear(wx - dx_b, wy - dy_b).2;
                                if off == 0.0 {
                                    cos_mid = c_g;
                                }
                            }
                            (r_acc, g_acc, b_acc, cos_mid)
                        } else {
                            let (dx_r, dy_r, _) = evaluate_hollow_drop_offset(
                                p_x, p_y, half_w, half_h, rad, params, ior_r,
                            );
                            let (dx_g, dy_g, c_g) = evaluate_hollow_drop_offset(
                                p_x, p_y, half_w, half_h, rad, params, ior_g,
                            );
                            let (dx_b, dy_b, _) = evaluate_hollow_drop_offset(
                                p_x, p_y, half_w, half_h, rad, params, ior_b,
                            );
                            (
                                buf.sample_bilinear(wx - dx_r, wy - dy_r).0,
                                buf.sample_bilinear(wx - dx_g, wy - dy_g).1,
                                buf.sample_bilinear(wx - dx_b, wy - dy_b).2,
                                c_g,
                            )
                        }
                    } else {
                        let cos_t1 = if edge_dist < border_w {
                            let u = (1.0 - edge_dist / border_w).clamp(0.0, 1.0);
                            let u_smooth = u * u * (3.0 - 2.0 * u);
                            let sin_rim = u_smooth.powf(0.75) * 0.965;
                            (1.0 - sin_rim * sin_rim).max(0.0).sqrt()
                        } else {
                            1.0
                        };
                        (base_rgb.0, base_rgb.1, base_rgb.2, cos_t1)
                    };

                    // Fast-path clear hollow interior pixels (u_vol == 0): skip TIR inner-light
                    // piping, environmental reflection, and Fresnel powf math.
                    if edge_dist < border_w * 1.15 {
                        let u_vol = (1.0 - edge_dist / (border_w * 1.15)).clamp(0.0, 1.0);
                        let ndl1 = (nx * l1x + ny * l1y).max(0.0);
                        let ndl2 = (nx * l2x + ny * l2y).max(0.0);

                        // Inner-light border illumination (Total Internal Reflection / light piping):
                        // light from inside the hollow cavity travels outward and lights up the curved
                        // glass border it strikes with its own local color and brightness.
                        let mut inner_r = 0.0;
                        let mut inner_g = 0.0;
                        let mut inner_b = 0.0;
                        if inner_strength > 0.001 {
                            let u_rim = (1.0 - edge_dist / border_w).clamp(0.0, 1.0);
                            let u_sm = u_rim * u_rim * (3.0 - 2.0 * u_rim);
                            let sin_rim = u_sm.powf(0.75) * 0.965;
                            let tir_factor = compute_tir_coupling(sin_rim, ior_base)
                                * smoothstep(0.0, 0.22, u_rim)
                                * inner_strength;

                            if tir_factor > 0.001 {
                                // 1) Transmitted backdrop light traced radially inward along -normal.
                                if let Some(buf) = bg {
                                    for &(depth_mul, wt) in
                                        &[(0.55, 0.50), (1.15, 0.32), (1.90, 0.18)]
                                    {
                                        let dist_in = border_w * depth_mul;
                                        let (sr, sg, sb) = buf
                                            .sample_bilinear(wx - nx * dist_in, wy - ny * dist_in);
                                        let lum = 0.2126 * sr + 0.7152 * sg + 0.0722 * sb;
                                        let sat = sr.max(sg).max(sb) - sr.min(sg).min(sb);
                                        let energy = smoothstep(0.14, 0.85, lum + sat * 0.65);
                                        let boost = wt * energy * 0.92;
                                        inner_r += sr * boost;
                                        inner_g += sg * boost;
                                        inner_b += sb * boost;
                                    }
                                }

                                // 2) Analytic inner UI light emitters hitting the curved wall from inside.
                                for l in inner_lights {
                                    let vx = fx - l.x;
                                    let vy = fy - l.y;
                                    let dist = (vx * vx + vy * vy).sqrt().max(1e-4);
                                    let hit = ((vx / dist) * nx + (vy / dist) * ny).max(0.0);
                                    let falloff = l.radius.max(4.0) + border_w * 1.8;
                                    let att = l.intensity / (1.0 + (dist / falloff).powi(2));
                                    let w_dir = att * (0.25 + 0.75 * hit.powf(1.2));
                                    inner_r += l.r * w_dir;
                                    inner_g += l.g * w_dir;
                                    inner_b += l.b * w_dir;
                                }

                                // Screen-blend piped inner light onto the curved border (keep interior clear).
                                let pipe_r = (inner_r * tir_factor * 0.72).clamp(0.0, 0.85);
                                let pipe_g = (inner_g * tir_factor * 0.72).clamp(0.0, 0.85);
                                let pipe_b = (inner_b * tir_factor * 0.72).clamp(0.0, 0.85);
                                cr_v = 1.0 - (1.0 - cr_v) * (1.0 - pipe_r);
                                cg_v = 1.0 - (1.0 - cg_v) * (1.0 - pipe_g);
                                cb_v = 1.0 - (1.0 - cb_v) * (1.0 - pipe_b);
                            }
                        }

                        // Subtle external environmental Fresnel reflection (10-15% strictly on the
                        // grazing outer rim): samples the surrounding wallpaper just outside the
                        // glass contour along +normal so bright nearby colors subtly kiss the edge
                        // without ever clouding the clear hollow interior.
                        let rim_zone = smoothstep(0.35, 1.0, u_vol);
                        if rim_zone > 0.001 {
                            let fresnel = schlick_fresnel(cos_t1, ior_base);
                            let dir_light = 0.28 + 0.72 * ndl1.powf(1.8) + 0.32 * ndl2.powf(2.2);

                            let mut env_r = tint_r;
                            let mut env_g = tint_g;
                            let mut env_b = tint_b;
                            let mut has_env = false;
                            if !is_error
                                && rim_zone > 0.01
                                && let Some(buf) = bg
                            {
                                let d_near = edge_dist + border_w * 0.65;
                                let d_far = edge_dist + border_w * 1.45;
                                let (e1r, e1g, e1b) =
                                    buf.sample_bilinear(wx + nx * d_near, wy + ny * d_near);
                                let (e2r, e2g, e2b) =
                                    buf.sample_bilinear(wx + nx * d_far, wy + ny * d_far);
                                env_r = e1r * 0.62 + e2r * 0.38;
                                env_g = e1g * 0.62 + e2g * 0.38;
                                env_b = e1b * 0.62 + e2b * 0.38;
                                has_env = true;

                                let env_dir =
                                    0.58 + 0.42 * (ndl1.powf(1.4) + 0.35 * ndl2.powf(1.8)).min(1.0);
                                let env_fresnel = 0.30 + 0.70 * fresnel.powf(0.55);
                                let env_mix = (rim_zone
                                    * rim_zone
                                    * env_fresnel
                                    * env_dir
                                    * 0.16
                                    * fresnel_scale)
                                    .min(0.18);
                                cr_v = (cr_v + (env_r - cr_v) * env_mix).clamp(0.0, 1.0);
                                cg_v = (cg_v + (env_g - cg_v) * env_mix).clamp(0.0, 1.0);
                                cb_v = (cb_v + (env_b - cb_v) * env_mix).clamp(0.0, 1.0);
                            }

                            // Pure physical Schlick Fresnel grazing highlight tinted by local inner light
                            // and surrounding environment (never a painted white wireframe border).
                            let f_mix = if is_error {
                                (rim_zone * 0.42).min(0.42)
                            } else {
                                (fresnel * rim_zone * dir_light * 0.20 * fresnel_scale).min(0.34)
                            };
                            let inner_max = inner_r.max(inner_g).max(inner_b);
                            let (mut fr_r, mut fr_g, mut fr_b) = if is_error || inner_max <= 0.02 {
                                (tint_r, tint_g, tint_b)
                            } else {
                                let w_in = (inner_max * 1.4).clamp(0.0, 0.88);
                                let nr = (inner_r / inner_max).clamp(0.0, 1.0);
                                let ng = (inner_g / inner_max).clamp(0.0, 1.0);
                                let nb = (inner_b / inner_max).clamp(0.0, 1.0);
                                (
                                    tint_r + (nr - tint_r) * w_in,
                                    tint_g + (ng - tint_g) * w_in,
                                    tint_b + (nb - tint_b) * w_in,
                                )
                            };
                            if has_env {
                                fr_r = fr_r * 0.65 + env_r * 0.35;
                                fr_g = fr_g * 0.65 + env_g * 0.35;
                                fr_b = fr_b * 0.65 + env_b * 0.35;
                            }
                            cr_v = (cr_v + (fr_r - cr_v) * f_mix).clamp(0.0, 1.0);
                            cg_v = (cg_v + (fr_g - cg_v) * f_mix).clamp(0.0, 1.0);
                            cb_v = (cb_v + (fr_b - cb_v) * f_mix).clamp(0.0, 1.0);
                        }
                    }

                    let out_a = (mask * alpha).clamp(0.0, 1.0);
                    data[idx] = (cb_v * out_a * 255.0 + 0.5) as u8;
                    data[idx + 1] = (cg_v * out_a * 255.0 + 0.5) as u8;
                    data[idx + 2] = (cr_v * out_a * 255.0 + 0.5) as u8;
                    data[idx + 3] = (out_a * 255.0 + 0.5) as u8;
                }
            }
        }
        glass.mark_dirty();

        cr.new_path();
        cr.save().ok();
        let _ = cr.set_source_surface(&glass, x.floor() - pad_f, y.floor() - pad_f);
        let _ = cr.paint();
        cr.restore().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snell_law_matches_exact_refraction_angle() {
        let ior = 1.50;
        let t1 = 0.6_f64; // radians
        let s1 = t1.sin();
        let t2 = (s1 / ior).asin();
        let expected = 20.0 * (t1 - t2).tan();
        let got = snell_lateral_displacement(s1, ior, 20.0);
        assert!((got - expected).abs() < 1e-6);
        assert_eq!(snell_lateral_displacement(0.0, ior, 20.0), 0.0);
    }

    #[test]
    fn hollow_body_has_slight_nonzero_displacement() {
        let params = HollowGlassParams::default();
        let (dx, dy, _) = evaluate_hollow_drop_offset(60.0, 0.0, 150.0, 80.0, 24.0, &params, 1.50);
        assert!(dx > 0.2 && dx < 6.0, "expected subtle body shift, got {dx}");
        assert!(dy.abs() < 1e-6);
    }

    #[test]
    fn curved_border_refraction_width_scales_with_glass_thickness() {
        let thin = HollowGlassParams {
            thickness_px: 10.0,
            ..HollowGlassParams::default()
        };
        let thick = HollowGlassParams {
            thickness_px: 32.0,
            ..HollowGlassParams::default()
        };
        // At 18px inside the right edge, thin glass is in the hollow body while thick glass
        // is already inside its curved refraction border meniscus.
        let (dx_thin, _, _) =
            evaluate_hollow_drop_offset(132.0, 0.0, 150.0, 80.0, 20.0, &thin, 1.50);
        let (dx_thick, _, _) =
            evaluate_hollow_drop_offset(132.0, 0.0, 150.0, 80.0, 20.0, &thick, 1.50);
        assert!(
            dx_thick > dx_thin * 2.5,
            "thick border ({dx_thick}) should refract much more than thin hollow body ({dx_thin})"
        );
    }

    #[test]
    fn cauchy_dispersion_separates_blue_more_than_red() {
        let params = HollowGlassParams::default();
        let (dx_r, _, _) =
            evaluate_hollow_drop_offset(144.0, 0.0, 150.0, 80.0, 20.0, &params, 1.50 - 0.018);
        let (dx_b, _, _) =
            evaluate_hollow_drop_offset(144.0, 0.0, 150.0, 80.0, 20.0, &params, 1.50 + 0.024);
        assert!(
            dx_b > dx_r,
            "higher blue IOR ({dx_b}) must bend more than red ({dx_r})"
        );
    }

    #[test]
    fn tir_coupling_zero_in_body_and_strong_past_critical_angle() {
        assert_eq!(compute_tir_coupling(0.10, 1.50), 0.0);
        let strong = compute_tir_coupling(0.92, 1.50);
        assert!(
            strong > 0.90,
            "expected strong TIR past critical angle, got {strong}"
        );
    }

    #[test]
    fn inner_light_hits_nearest_facing_border_stronger_than_far_border() {
        let mut surf = cairo::ImageSurface::create(cairo::Format::ARgb32, 220, 100).unwrap();
        let cr = cairo::Context::new(&surf).unwrap();
        cr.set_source_rgb(0.05, 0.05, 0.07);
        cr.paint().unwrap();
        let params = HollowGlassParams {
            thickness_px: 20.0,
            inner_light_strength: 1.4,
            ..HollowGlassParams::default()
        };
        let lights = [InnerLight {
            x: 22.0,
            y: 32.0,
            radius: 18.0,
            r: 1.0,
            g: 0.25,
            b: 0.1,
            intensity: 1.0,
        }];
        draw_hollow_liquid_glass_pill_with_lights(
            &cr, 20.0, 18.0, 180.0, 64.0, 32.0, None, 1.0, false, &params, &lights,
        );
        drop(cr);
        let stride = surf.stride() as usize;
        let data = surf.data().unwrap();
        // Sample inside left curved edge (x=23, y=50) vs far right curved edge (x=197, y=50)
        let left_r = data[50 * stride + 23 * 4 + 2];
        let right_r = data[50 * stride + 197 * 4 + 2];
        assert!(
            left_r > right_r + 25,
            "left border ({left_r}) should glow warmer than far right border ({right_r})"
        );
    }

    #[test]
    fn environmental_reflection_tints_grazing_rim_without_clouding_interior() {
        let make_bg = |outer_r: u8| {
            let mut buf = cairo::ImageSurface::create(cairo::Format::ARgb32, 240, 120).unwrap();
            let cr = cairo::Context::new(&buf).unwrap();
            // Bright exterior surroundings, dark interior behind the pill (x in 30..210, y in 28..92)
            cr.set_source_rgb(outer_r as f64 / 255.0, 0.04, 0.04);
            cr.paint().unwrap();
            cr.set_source_rgb(0.05, 0.05, 0.07);
            cr.rectangle(30.0, 28.0, 180.0, 64.0);
            cr.fill().unwrap();
            drop(cr);
            BgPixelBuffer::from_image_surface(&mut buf).unwrap()
        };

        let render_pill = |bg: &BgPixelBuffer| {
            let mut surf = cairo::ImageSurface::create(cairo::Format::ARgb32, 240, 120).unwrap();
            let cr = cairo::Context::new(&surf).unwrap();
            let params = HollowGlassParams {
                thickness_px: 18.0,
                ..HollowGlassParams::default()
            };
            draw_hollow_liquid_glass_pill_with_lights(
                &cr,
                30.0,
                28.0,
                180.0,
                64.0,
                32.0,
                Some(bg),
                1.0,
                false,
                &params,
                &[],
            );
            drop(cr);
            let stride = surf.stride() as usize;
            let data = surf.data().unwrap();
            // Grazing left rim pixel (x=31, y=60) and hollow center pixel (x=120, y=60)
            let rim_r = data[60 * stride + 31 * 4 + 2];
            let center_r = data[60 * stride + 120 * 4 + 2];
            (rim_r, center_r)
        };

        let (rim_bright, center_bright) = render_pill(&make_bg(250));
        let (rim_dark, center_dark) = render_pill(&make_bg(12));
        assert!(
            rim_bright > rim_dark + 10,
            "bright surroundings should subtly reflect on grazing rim ({rim_bright} vs {rim_dark})"
        );
        assert!(
            (center_bright as i32 - center_dark as i32).abs() <= 2,
            "hollow interior must stay unaffected by outer environmental reflection ({center_bright} vs {center_dark})"
        );
    }
}
