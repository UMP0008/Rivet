use crate::model::{
    Annotation, AnnotationTool, CaptureMode, Rect, ResizeHandle, ScreenshotModel, swatch_color,
};
use crate::render::{ToolbarHit, draw_overlay, export_annotated_png, layout_toolbar};
use gtk::cairo::{Context, Format, ImageSurface};
use gtk::gdk;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::prelude::*;
use rivet_services::compositor::{HyprlandBackend, WindowRect};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub enum ScreenshotEvent {
    Copied { width: i32, height: i32 },
    Saved { path: PathBuf, width: i32, height: i32 },
    CopiedAndSaved { path: PathBuf, width: i32, height: i32 },
    Countdown { seconds: u8 },
    Error(String),
}

#[derive(Clone, Copy, Debug)]
enum DragAction {
    NewSelection { start_x: f64, start_y: f64 },
    ResizeSelection { base: Rect, handle: ResizeHandle },
    Annotate { start_x: f64, start_y: f64 },
}

struct Runtime {
    window: gtk::ApplicationWindow,
    canvas: gtk::DrawingArea,
    accent: (u8, u8, u8),
    model: ScreenshotModel,
    source: Option<ImageSurface>,
    temp_path: Option<PathBuf>,
    hovered_btn: Option<ToolbarHit>,
    pointer: Option<(f64, f64)>,
    drag: Option<DragAction>,
    on_event: Rc<dyn Fn(ScreenshotEvent)>,
}

#[derive(Clone)]
pub struct ScreenshotOverlay {
    rt: Rc<RefCell<Runtime>>,
    open: Rc<Cell<bool>>,
    capturing: Rc<Cell<bool>>,
}

impl ScreenshotOverlay {
    pub fn new(
        app: &gtk::Application,
        accent: (u8, u8, u8),
        on_event: impl Fn(ScreenshotEvent) + 'static,
    ) -> Self {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Rivet Screenshot")
            .decorated(false)
            .resizable(false)
            .build();
        window.add_css_class("rivet-transparent");

        #[cfg(feature = "layer-shell")]
        {
            use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
            window.init_layer_shell();
            window.set_namespace(Some("rivet-screenshot"));
            window.set_layer(Layer::Overlay);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::Exclusive);
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, true);
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, true);
        }

        let canvas = gtk::DrawingArea::new();
        canvas.set_hexpand(true);
        canvas.set_vexpand(true);
        canvas.set_cursor_from_name(Some("crosshair"));
        window.set_child(Some(&canvas));

        let on_event: Rc<dyn Fn(ScreenshotEvent)> = Rc::new(on_event);
        let rt = Rc::new(RefCell::new(Runtime {
            window: window.clone(),
            canvas: canvas.clone(),
            accent,
            model: ScreenshotModel::new(1920.0, 1080.0),
            source: None,
            temp_path: None,
            hovered_btn: None,
            pointer: None,
            drag: None,
            on_event,
        }));

        let overlay = Self {
            rt: rt.clone(),
            open: Rc::new(Cell::new(false)),
            capturing: Rc::new(Cell::new(false)),
        };

        // Draw callback
        {
            let rt_draw = rt.clone();
            canvas.set_draw_func(move |_area, cr, w, h| {
                let mut r = rt_draw.borrow_mut();
                let wf = w as f64;
                let hf = h as f64;
                r.model.screen_w = wf;
                r.model.screen_h = hf;
                let accent = r.accent;
                let hovered = r.hovered_btn;
                let pointer = r.pointer;
                let Runtime {
                    ref mut source,
                    ref model,
                    ..
                } = *r;
                if let Some(surf) = source.as_mut() {
                    draw_overlay(cr, wf, hf, surf, model, accent, hovered, pointer);
                }
            });
        }

        // Pointer motion (hover buttons + crosshair guides + window snap + cursor feedback)
        {
            let motion = gtk::EventControllerMotion::new();
            let rt_m = rt.clone();
            motion.connect_motion(move |_, x, y| {
                let mut r = rt_m.borrow_mut();
                r.pointer = Some((x, y));
                if r.drag.is_some() {
                    return;
                }
                let layout = layout_toolbar(r.model.screen_w, r.model.screen_h, &r.model);
                let hit = layout
                    .buttons
                    .iter()
                    .find(|b| b.rect.contains(x, y))
                    .map(|b| b.hit);
                let mut dirty = hit != r.hovered_btn
                    || (r.model.mode == CaptureMode::Region && r.model.selection.is_none());
                r.hovered_btn = hit;

                let cursor_name = if hit.is_some() {
                    "pointer"
                } else if r.model.tool == AnnotationTool::Select
                    && r.model.hit_test_selection_handle(x, y) == Some(ResizeHandle::Move)
                {
                    "move"
                } else {
                    "crosshair"
                };
                r.canvas.set_cursor_from_name(Some(cursor_name));

                if hit.is_none() && r.model.mode == CaptureMode::Window && r.model.selection.is_none() {
                    let prev = r.model.hovered_window.as_ref().map(|w| w.address.clone());
                    r.model.update_hovered_window(x, y);
                    let next = r.model.hovered_window.as_ref().map(|w| w.address.clone());
                    if prev != next {
                        dirty = true;
                    }
                }
                if dirty {
                    r.canvas.queue_draw();
                }
            });
            canvas.add_controller(motion);
        }

        // Right-click cancels immediately
        {
            let rclick = gtk::GestureClick::new();
            rclick.set_button(3);
            let ov = overlay.clone();
            rclick.connect_pressed(move |_, _, _, _| {
                ov.close();
            });
            canvas.add_controller(rclick);
        }

        // Left-button drag & toolbar clicks
        {
            let drag_ctl = gtk::GestureDrag::new();
            drag_ctl.set_button(1);

            let ov_begin = overlay.clone();
            drag_ctl.connect_drag_begin(move |_, sx, sy| {
                let toolbar_hit = {
                    let r = ov_begin.rt.borrow();
                    let layout = layout_toolbar(r.model.screen_w, r.model.screen_h, &r.model);
                    layout
                        .buttons
                        .iter()
                        .find(|b| b.rect.contains(sx, sy))
                        .map(|b| b.hit)
                };

                if let Some(hit) = toolbar_hit {
                    ov_begin.handle_toolbar_click(hit);
                    return;
                }

                let mut r = ov_begin.rt.borrow_mut();
                if r.model.mode == CaptureMode::Window && r.model.selection.is_none() {
                    r.model.update_hovered_window(sx, sy);
                    if let Some(hw) = r.model.hovered_window.clone() {
                        r.model.selection = Some(Rect {
                            x: hw.x as f64,
                            y: hw.y as f64,
                            w: hw.width as f64,
                            h: hw.height as f64,
                        });
                        r.canvas.queue_draw();
                    }
                    return;
                }

                // Annotation drawing if a non-Select tool is active and selection exists
                if r.model.selection.is_some() && r.model.tool != AnnotationTool::Select {
                    let color = swatch_color(r.model.color_index, r.accent);
                    let width = r.model.stroke_size.width();
                    let ann = match r.model.tool {
                        AnnotationTool::Pen => Annotation::Pen {
                            points: vec![(sx, sy)],
                            color,
                            width,
                            alpha: 1.0,
                        },
                        AnnotationTool::Highlighter => Annotation::Pen {
                            points: vec![(sx, sy)],
                            color,
                            width: width * 3.2,
                            alpha: 0.36,
                        },
                        AnnotationTool::Arrow => Annotation::Arrow {
                            x0: sx,
                            y0: sy,
                            x1: sx,
                            y1: sy,
                            color,
                            width,
                        },
                        AnnotationTool::Rect => Annotation::Rect {
                            rect: Rect {
                                x: sx,
                                y: sy,
                                w: 0.0,
                                h: 0.0,
                            },
                            color,
                            width,
                        },
                        AnnotationTool::Redact => Annotation::Redact {
                            rect: Rect {
                                x: sx,
                                y: sy,
                                w: 0.0,
                                h: 0.0,
                            },
                            block_size: 14,
                        },
                        AnnotationTool::Select => unreachable!(),
                    };
                    r.model.active_annotation = Some(ann);
                    r.drag = Some(DragAction::Annotate {
                        start_x: sx,
                        start_y: sy,
                    });
                    r.canvas.queue_draw();
                    return;
                }

                // Selection resize / move if clicking on existing selection
                if let Some(handle) = r.model.hit_test_selection_handle(sx, sy)
                    && let Some(base) = r.model.selection
                {
                    r.drag = Some(DragAction::ResizeSelection { base, handle });
                    return;
                }

                // Otherwise start a fresh region selection
                r.model.mode = CaptureMode::Region;
                r.model.tool = AnnotationTool::Select;
                r.model.selection = Some(Rect {
                    x: sx,
                    y: sy,
                    w: 0.0,
                    h: 0.0,
                });
                r.drag = Some(DragAction::NewSelection {
                    start_x: sx,
                    start_y: sy,
                });
                r.canvas.queue_draw();
            });

            let rt_upd = rt.clone();
            drag_ctl.connect_drag_update(move |_, dx, dy| {
                let mut r = rt_upd.borrow_mut();
                let Some(action) = r.drag else {
                    return;
                };
                match action {
                    DragAction::NewSelection { start_x, start_y } => {
                        let rect = Rect::from_points(start_x, start_y, start_x + dx, start_y + dy)
                            .clamp_to(r.model.screen_w, r.model.screen_h);
                        r.model.selection = Some(rect);
                    }
                    DragAction::ResizeSelection { base, handle } => {
                        r.model.apply_resize(base, handle, dx, dy);
                    }
                    DragAction::Annotate { start_x, start_y } => {
                        let cx = start_x + dx;
                        let cy = start_y + dy;
                        if let Some(ref mut active) = r.model.active_annotation {
                            match active {
                                Annotation::Pen { points, .. } => {
                                    if let Some(&(lx, ly)) = points.last() {
                                        if (cx - lx).hypot(cy - ly) >= 2.0 {
                                            points.push((cx, cy));
                                        }
                                    } else {
                                        points.push((cx, cy));
                                    }
                                }
                                Annotation::Arrow { x1, y1, .. } => {
                                    *x1 = cx;
                                    *y1 = cy;
                                }
                                Annotation::Rect { rect, .. }
                                | Annotation::Redact { rect, .. } => {
                                    *rect = Rect::from_points(start_x, start_y, cx, cy);
                                }
                            }
                        }
                    }
                }
                r.canvas.queue_draw();
            });

            let rt_end = rt.clone();
            drag_ctl.connect_drag_end(move |_, _, _| {
                let mut r = rt_end.borrow_mut();
                let action = r.drag.take();
                if let Some(DragAction::NewSelection { .. }) = action
                    && let Some(sel) = r.model.selection
                    && (sel.w < 8.0 || sel.h < 8.0)
                {
                    r.model.selection = None;
                }
                if let Some(active) = r.model.active_annotation.take() {
                    r.model.annotations.push(active);
                }
                r.canvas.queue_draw();
            });

            canvas.add_controller(drag_ctl);
        }

        // Keyboard shortcuts: Esc, Enter, Shift+Enter, Ctrl+C, Ctrl+S, Ctrl+Z
        {
            let key = gtk::EventControllerKey::new();
            let ov_k = overlay.clone();
            key.connect_key_pressed(move |_, keyval, _, mods| {
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                match keyval {
                    gdk::Key::Escape => {
                        ov_k.close();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                        ov_k.finish_capture(true, true);
                        glib::Propagation::Stop
                    }
                    gdk::Key::c | gdk::Key::C if ctrl => {
                        ov_k.finish_capture(true, false);
                        glib::Propagation::Stop
                    }
                    gdk::Key::s | gdk::Key::S if ctrl => {
                        ov_k.finish_capture(false, true);
                        glib::Propagation::Stop
                    }
                    gdk::Key::z | gdk::Key::Z if ctrl => {
                        let mut r = ov_k.rt.borrow_mut();
                        r.model.undo();
                        r.canvas.queue_draw();
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
            window.add_controller(key);
        }

        overlay
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    pub fn set_accent(&self, accent: (u8, u8, u8)) {
        let mut r = self.rt.borrow_mut();
        r.accent = accent;
        if self.open.get() {
            r.canvas.queue_draw();
        }
    }

    pub fn close(&self) {
        self.open.set(false);
        self.capturing.set(false);
        let mut r = self.rt.borrow_mut();
        r.window.set_visible(false);
        r.source = None;
        r.drag = None;
        r.hovered_btn = None;
        if let Some(path) = r.temp_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn open(&self) {
        self.open_after_delay(220, None);
    }

    fn open_after_delay(&self, delay_ms: u64, preserve_selection: Option<Rect>) {
        if self.capturing.get() {
            return;
        }
        self.capturing.set(true);

        let ov = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
            glib::MainContext::default().spawn_local(async move {
                let result = gtk::gio::spawn_blocking(capture_freeze_frame_and_windows)
                    .await
                    .unwrap_or_else(|_| Err("screenshot capture task failed".into()));
                ov.capturing.set(false);
                match result {
                    Ok((tmp_path, windows)) => match load_png_as_image_surface(&tmp_path) {
                        Ok(surf) => {
                            let mut r = ov.rt.borrow_mut();
                            if let Some(old) = r.temp_path.replace(tmp_path) {
                                let _ = std::fs::remove_file(old);
                            }
                            let sw = surf.width() as f64;
                            let sh = surf.height() as f64;
                            r.model.reset(sw, sh, windows);
                            if let Some(sel) = preserve_selection {
                                r.model.selection = Some(sel);
                            }
                            r.source = Some(surf);
                            r.hovered_btn = None;
                            r.drag = None;
                            r.window.set_visible(true);
                            r.window.present();
                            r.canvas.queue_draw();
                            ov.open.set(true);
                        }
                        Err(e) => {
                            let _ = std::fs::remove_file(&tmp_path);
                            (ov.rt.borrow().on_event)(ScreenshotEvent::Error(format!(
                                "PNG decode failed: {e}"
                            )));
                        }
                    },
                    Err(e) => {
                        (ov.rt.borrow().on_event)(ScreenshotEvent::Error(e));
                    }
                }
            });
        });
    }

    fn handle_toolbar_click(&self, hit: ToolbarHit) {
        match hit {
            ToolbarHit::Mode(mode) => {
                let mut r = self.rt.borrow_mut();
                r.model.set_mode(mode);
                r.canvas.queue_draw();
            }
            ToolbarHit::CycleDelay => {
                let secs = {
                    let mut r = self.rt.borrow_mut();
                    r.model.cycle_delay();
                    r.canvas.queue_draw();
                    r.model.delay_secs
                };
                if secs > 0 {
                    // Hide overlay, wait N seconds, and recapture a fresh frame cleanly!
                    let on_event = self.rt.borrow().on_event.clone();
                    let prev_sel = self.rt.borrow().model.selection;
                    self.close();
                    on_event(ScreenshotEvent::Countdown { seconds: secs });
                    self.open_after_delay((secs as u64) * 1000, prev_sel);
                }
            }
            ToolbarHit::ToggleAnnotate => {
                let mut r = self.rt.borrow_mut();
                r.model.show_annotations_bar = !r.model.show_annotations_bar;
                if !r.model.show_annotations_bar {
                    r.model.tool = AnnotationTool::Select;
                }
                r.canvas.queue_draw();
            }
            ToolbarHit::Shutter => self.finish_capture(true, true),
            ToolbarHit::Cancel => self.close(),
            ToolbarHit::Tool(tool) => {
                let mut r = self.rt.borrow_mut();
                r.model.tool = tool;
                r.canvas.queue_draw();
            }
            ToolbarHit::Color(idx) => {
                let mut r = self.rt.borrow_mut();
                r.model.color_index = idx;
                r.canvas.queue_draw();
            }
            ToolbarHit::CycleStroke => {
                let mut r = self.rt.borrow_mut();
                r.model.stroke_size = r.model.stroke_size.next();
                r.canvas.queue_draw();
            }
            ToolbarHit::Undo => {
                let mut r = self.rt.borrow_mut();
                r.model.undo();
                r.canvas.queue_draw();
            }
            ToolbarHit::ClearAnnotations => {
                let mut r = self.rt.borrow_mut();
                r.model.clear_annotations();
                r.canvas.queue_draw();
            }
        }
    }

    fn finish_capture(&self, copy: bool, save: bool) {
        let export_res = {
            let mut r = self.rt.borrow_mut();
            let sel = r.model.selection.unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                w: r.model.screen_w,
                h: r.model.screen_h,
            });
            let sw = r.model.screen_w;
            let sh = r.model.screen_h;
            let anns = r.model.annotations.clone();
            let Some(surf) = r.source.as_mut() else {
                return;
            };
            export_annotated_png(surf, sw, sh, sel, &anns)
        };

        let on_event = self.rt.borrow().on_event.clone();
        self.close();

        let (png_bytes, out_w, out_h) = match export_res {
            Ok(v) => v,
            Err(e) => {
                on_event(ScreenshotEvent::Error(e));
                return;
            }
        };

        glib::MainContext::default().spawn_local(async move {
            let ev = gtk::gio::spawn_blocking(move || {
                if copy
                    && let Err(e) = copy_png_to_clipboard(&png_bytes)
                {
                    return ScreenshotEvent::Error(e);
                }

                let saved_path = if save {
                    match save_png_to_pictures(&png_bytes) {
                        Ok(p) => Some(p),
                        Err(e) => return ScreenshotEvent::Error(e),
                    }
                } else {
                    None
                };

                match (copy, saved_path) {
                    (true, Some(path)) => ScreenshotEvent::CopiedAndSaved {
                        path,
                        width: out_w,
                        height: out_h,
                    },
                    (false, Some(path)) => ScreenshotEvent::Saved {
                        path,
                        width: out_w,
                        height: out_h,
                    },
                    _ => ScreenshotEvent::Copied {
                        width: out_w,
                        height: out_h,
                    },
                }
            })
            .await
            .unwrap_or_else(|_| ScreenshotEvent::Error("screenshot export task failed".into()));
            on_event(ev);
        });
    }
}

fn load_png_as_image_surface(path: &std::path::Path) -> Result<ImageSurface, String> {
    let pixbuf = Pixbuf::from_file(path).map_err(|e| e.to_string())?;
    let w = pixbuf.width();
    let h = pixbuf.height();
    let surf = ImageSurface::create(Format::ARgb32, w, h).map_err(|e| e.to_string())?;
    {
        let cr = Context::new(&surf).map_err(|e| e.to_string())?;
        cr.set_source_pixbuf(&pixbuf, 0.0, 0.0);
        cr.paint().map_err(|e| e.to_string())?;
    }
    Ok(surf)
}

fn capture_freeze_frame_and_windows() -> Result<(PathBuf, Vec<WindowRect>), String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp_path = std::env::temp_dir().join(format!("rivet-shot-{ts}.png"));

    let status = Command::new("grim")
        .args(["-t", "png", "-l", "0"])
        .arg(&tmp_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| format!("failed to launch grim: {e}"))?;
    if !status.success() {
        return Err("grim failed to capture screen".into());
    }

    let windows = HyprlandBackend::from_env()
        .and_then(|hypr| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
                .map(|rt| rt.block_on(hypr.query_active_workspace_window_rects()))
        })
        .unwrap_or_default();

    Ok((tmp_path, windows))
}

fn copy_png_to_clipboard(png: &[u8]) -> Result<(), String> {
    let mut child = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to launch wl-copy: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(png)
            .map_err(|e| format!("failed to write PNG to wl-copy: {e}"))?;
    }
    let _ = child.wait();
    Ok(())
}

fn save_png_to_pictures(png: &[u8]) -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME not set".to_string())?;
    let dir = home.join("Pictures").join("Screenshots");
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create Screenshots dir: {e}"))?;
    let stamp = glib::DateTime::now_local()
        .and_then(|dt| dt.format("%Y%m%d-%H%M%S"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "capture".into());
    let path = dir.join(format!("rivet-{stamp}.png"));
    std::fs::write(&path, png).map_err(|e| format!("failed to write screenshot: {e}"))?;
    Ok(path)
}
