//! The Eyedropper's magnifier on the canvas (Preferences › General › Show Magnifier While Sampling
//! with the Eyedropper). While the Eyedropper is over the canvas, a square by the pointer shows the
//! canvas around it [`ZOOM`] times larger: the pasteboard, the artboards' paper and the art, drawn
//! again at that zoom so that edges stay sharp. The spot under the pointer is outlined, and the
//! strip below the square shows the color a click there samples, from the document (the color
//! under the pointer, or the artboard's background: [`vectorcraft_engine::Session::eyedropper_preview`]),
//! as a chip and its values. Dragged off the canvas, the screen sampler's own magnifier takes over
//! ([`crate::screen_color::start_held`]).

use std::cell::RefCell;

use egui::{Color32, Pos2, Rect, Stroke, StrokeKind, Ui, pos2, vec2};
use vectorcraft_color::Color;
use vectorcraft_geom::{Affine, Point};

use super::{Drag, Xf, drag_id, frame_options, paint_paper};
use crate::VectorcraftApp;
use crate::theme::Tokens;

/// The magnified square's side, in points.
const SIZE: f32 = 132.0;
/// How far the magnifier sits from the pointer, in points.
const OFFSET: f32 = 26.0;
/// The height of the strip with the color, and the gap above it, in points.
const LABEL: f32 = 26.0;
const GAP: f32 = 4.0;
/// How many times larger than the canvas the magnifier shows the art.
const ZOOM: f64 = 8.0;
/// A magnified image that took longer than this (ms) to draw is drawn again only once the pointer
/// rests; until then the last one moves with the pointer.
const HEAVY_MS: f64 = 16.0;

/// What a magnified image shows: the document as it is, around `at`, at the canvas's zoom,
/// rotation and pixel density.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    doc: (u64, u64),
    at: Point,
    zoom: f64,
    rotation: f64,
    ppp: f32,
    outline: bool,
}

#[derive(Default)]
struct Loupe {
    tex: Option<egui::TextureHandle>,
    /// What the texture shows.
    shown: Option<Key>,
    last_ms: f64,
    /// The color a click samples at a point of a document revision.
    preview: Option<((u64, u64), Point, Option<Color>)>,
}

thread_local! {
    static LOUPE: RefCell<Loupe> = RefCell::new(Loupe::default());
    static RENDERER: RefCell<vectorcraft_render::Renderer> = RefCell::new(vectorcraft_render::Renderer::new());
}

/// Whether the magnifier shows: the Eyedropper samples (it doesn't lend Cmd's selection tool, Space
/// isn't panning), the preference is on, no screen sampler is open and the pointer is on the
/// canvas (`at`).
fn shows(app: &VectorcraftApp, ui: &Ui, at: Option<Pos2>) -> bool {
    let mods = super::drag::mods(ui.input(|i| i.modifiers), false);
    at.is_some()
        && app.session.tool_id() == "eyedropper"
        && app.session.prefs.eyedropper_magnifier
        && app.ui.screen_mode < 3
        && !crate::screen_color::open(app)
        && app.session.lent_tool_id(&mods).is_none()
        && !ui.input(|i| i.key_down(egui::Key::Space))
        && !matches!(
            ui.data(|d| d.get_temp::<Drag>(drag_id())),
            Some(Drag::Eyedropper { screen: true, .. } | Drag::Pan { .. } | Drag::ZoomBox { .. })
        )
}

/// Where the magnifier goes for the pointer at `p` on the canvas `canvas`: below and right of it,
/// or on the other side where that leaves the canvas. The magnified square, then the strip below.
fn place(canvas: Rect, p: Pos2) -> (Rect, Rect) {
    let total = vec2(SIZE, SIZE + GAP + LABEL);
    let mut x = p.x + OFFSET;
    if x + total.x > canvas.right() {
        x = p.x - OFFSET - total.x;
    }
    let mut y = p.y + OFFSET;
    if y + total.y > canvas.bottom() {
        y = p.y - OFFSET - total.y;
    }
    let min = pos2(x.max(canvas.left()), y.max(canvas.top()));
    let square = Rect::from_min_size(min, vec2(SIZE, SIZE));
    let strip = Rect::from_min_size(pos2(min.x, square.bottom() + GAP), vec2(SIZE, LABEL));
    (square, strip)
}

/// The color's values as the strip shows them: CMYK and gray as their ink percentages, RGB as its
/// hex, Lab as the hex it shows as.
fn describe(c: &Color) -> String {
    let pc = |v: f32| (v * 100.0).round();
    match *c {
        Color::Cmyk { c, m, y, k } => format!("C {}  M {}  Y {}  K {}", pc(c), pc(m), pc(y), pc(k)),
        Color::Gray { k } => format!("K {}%", pc(k)),
        Color::Rgb { .. } => c.to_hex().to_uppercase(),
        Color::Lab { .. } => {
            let s = crate::panels::c32(c);
            format!("#{:02X}{:02X}{:02X}", s.r(), s.g(), s.b())
        }
    }
}

/// Draws the magnifier over the canvas `canvas` (shown through `xf`) for the pointer, when it shows
/// ([`shows`]).
pub(super) fn show(app: &mut VectorcraftApp, ui: &Ui, canvas: Rect, xf: &Xf) {
    let at = ui.input(|i| i.pointer.hover_pos()).filter(|p| canvas.contains(*p) && app.hover_doc.is_some());
    if !shows(app, ui, at) {
        return;
    }
    let (Some(p), Some(st)) = (at, app.session.active()) else { return };
    let doc_at = xf.to_doc(p);
    let revision = (st.uid, st.revision);
    let ppp = ui.ctx().pixels_per_point();
    let outline = app.outline_view();
    let key = Key { doc: revision, at: doc_at, zoom: xf.zoom, rotation: xf.rot, ppp, outline };
    // The color a click samples here, worked out again only when the point or the document moves.
    let cached = LOUPE.with(|l| l.borrow().preview.filter(|(r, q, _)| *r == revision && *q == doc_at).map(|(_, _, c)| c));
    let color = match cached {
        Some(c) => c,
        None => {
            let view = app.view_info();
            let c = app.session.eyedropper_preview(view, doc_at);
            LOUPE.with(|l| l.borrow_mut().preview = Some((revision, doc_at, c)));
            c
        }
    };
    let Some(st) = app.session.active() else { return };
    let t = Tokens::get(ui.ctx());
    let (square, strip) = place(canvas, p);
    let mag = Xf { rect: square, zoom: xf.zoom * ZOOM, center: doc_at, rot: xf.rot };
    render(app, ui, key, square);
    let painter = ui.painter().with_clip_rect(canvas);
    painter.rect_filled(square.expand(1.0), 2.0, t.border);
    let inside = painter.with_clip_rect(square.intersect(canvas));
    paint_paper(app, st, ui, &inside, &mag, square, (&t, outline));
    LOUPE.with(|l| {
        let l = l.borrow();
        // The image drawn last, placed where its point is now: while a heavy document waits for the
        // pointer to rest, it moves with the pointer.
        if let (Some(tex), Some(k)) = (&l.tex, l.shown)
            && k.doc.0 == key.doc.0
            && k.zoom == key.zoom
            && k.rotation == key.rotation
            && k.ppp == key.ppp
        {
            let r = Rect::from_center_size(mag.to_screen(k.at), square.size());
            inside.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    });
    // The canvas pixel under the pointer, outlined in black and white so it shows on any color.
    let spot = Rect::from_center_size(square.center(), vec2(ZOOM as f32, ZOOM as f32));
    inside.rect_stroke(spot.expand(1.0), 0.0, Stroke::new(1.0, Color32::from_black_alpha(204)), StrokeKind::Middle);
    inside.rect_stroke(spot, 0.0, Stroke::new(1.0, Color32::from_white_alpha(230)), StrokeKind::Middle);
    // The color a click samples.
    painter.rect_filled(strip, 5.0, t.panel);
    painter.rect_stroke(strip, 5.0, Stroke::new(1.0, t.border), StrokeKind::Inside);
    let chip = Rect::from_center_size(pos2(strip.left() + 8.0 + 6.0, strip.center().y), vec2(12.0, 12.0));
    let font = egui::FontId::proportional(11.0);
    let text_at = pos2(chip.right() + 6.0, strip.center().y);
    match color {
        Some(c) => {
            painter.rect_filled(chip, 2.0, crate::panels::c32(&c));
            painter.rect_stroke(chip, 2.0, Stroke::new(1.0, t.border), StrokeKind::Outside);
            painter.text(text_at, egui::Align2::LEFT_CENTER, describe(&c), font, t.text);
        }
        None => {
            painter.text(pos2(strip.left() + 8.0, strip.center().y), egui::Align2::LEFT_CENTER, tl!("No color here"), font, t.text_dim);
        }
    }
}

/// Brings the magnified image up to `key` for the square `square`: drawn again when it shows
/// something else, except while a heavy document's pointer moves.
fn render(app: &VectorcraftApp, ui: &Ui, key: Key, square: Rect) {
    let (stale, heavy) = LOUPE.with(|l| {
        let l = l.borrow();
        (l.shown != Some(key), l.last_ms > HEAVY_MS && l.shown.is_some_and(|k| k.doc.0 == key.doc.0))
    });
    if !stale {
        return;
    }
    if heavy && ui.input(|i| i.pointer.is_moving()) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        return;
    }
    let Some(st) = app.session.active() else { return };
    let px = ((square.width() * key.ppp).round().max(1.0) as u32).min(4096);
    let half = f64::from(px) / 2.0;
    let view = Affine::translate((half, half))
        * Affine::rotate(key.rotation)
        * Affine::scale(key.zoom * ZOOM * f64::from(key.ppp))
        * Affine::translate(-key.at.to_vec2());
    let opts = match &app.canvas.key {
        Some(k) => frame_options(app, k, st.shown_mask(), true),
        None => vectorcraft_render::RenderOptions { outline: key.outline, background: None, artboards: false, ..Default::default() },
    };
    let t0 = crate::now_ms();
    let img = RENDERER.with(|r| r.borrow_mut().render(&st.doc, px, px, view, &opts));
    let ms = crate::now_ms() - t0;
    let image = crate::canvas::color_image(&img);
    LOUPE.with(|l| {
        let mut l = l.borrow_mut();
        match &mut l.tex {
            Some(tex) => tex.set(image, egui::TextureOptions::LINEAR),
            None => l.tex = Some(ui.ctx().load_texture("eyedropper-magnifier", image, egui::TextureOptions::LINEAR)),
        }
        l.shown = Some(key);
        l.last_ms = ms;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The magnifier sits below and right of the pointer, and flips to the other side near the
    /// canvas's right or bottom edge; the strip with the color is under the square.
    #[test]
    fn the_magnifier_stays_on_the_canvas() {
        let canvas = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0));
        let (square, strip) = place(canvas, pos2(100.0, 100.0));
        assert_eq!(square.min, pos2(126.0, 126.0));
        assert_eq!(strip.top(), square.bottom() + GAP);
        let (square, strip) = place(canvas, pos2(790.0, 590.0));
        assert!(square.right() <= 790.0 - OFFSET + 0.5 && strip.bottom() <= 590.0 - OFFSET + 0.5, "{square:?} {strip:?}");
        assert!(canvas.contains_rect(square) && canvas.contains_rect(strip));
    }

    /// The strip names CMYK and gray by their inks and RGB by its hex.
    #[test]
    fn colors_are_described_in_their_own_model() {
        assert_eq!(describe(&Color::cmyk(0.1, 0.2, 0.3, 0.4)), "C 10  M 20  Y 30  K 40");
        assert_eq!(describe(&Color::Gray { k: 0.25 }), "K 25%");
        assert_eq!(describe(&Color::rgb8(255, 128, 0)), "#FF8000");
    }
}
