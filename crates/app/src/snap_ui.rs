//! Snapping on the canvas (GD-03 in the UI): while an object is moved or resized with the mouse, its edges and
//! centre snap to the page edges and centre, the margins, grid and ruler guides and the edges and centres of the
//! other objects on the page, and a line across the page shows what it snapped to. While a tool draws a new
//! object, both of its corners snap the same way: the one the drag started from once, and the dragged one every
//! frame. Alt (Option on a Mac) places freely; pressed in the middle of a drawing drag it frees only the dragged
//! corner, since the first one is already placed.
//!
//! The engine decides (`Query::Snap`, which also honours "Snap to Guides" off); this module only asks it with the
//! right rectangle, keeps the answer for the frame and draws it. Nudging with the arrow keys never snaps.
//!
//! Proportions (UI-33). A corner drag keeps the object's proportions when `NewpubApp.proportional` is set: Shift
//! read every frame, like Alt, against the default of what is dragged (a picture's corner keeps them without
//! Shift, and Shift then frees it). The anchor corner never moves; the axis the pointer pulled furthest, relative
//! to the original size, leads, and only that edge snaps and shows its line; the other side follows the original
//! aspect. The same Shift makes a drawing drag a square, a circle or a 0°, 45° or 90° line: the longer pointer
//! offset leads (for a line, the nearest of the eight directions decides) and only it snaps. Edge handles are
//! always free, and so is a corner of a rect thinner than 1 pt, whose aspect is undefined.

use crate::{NewpubApp, Tool, fmt_num};
use egui::{Color32, Pos2, Stroke, Vec2};
use newpub_engine::Query;
use newpub_engine::action::Units;
use newpub_engine::core::{Orientation, Rect};

/// Snap distance in screen pixels (ARCHITECTURE.md §12).
const SNAP_PX: f32 = 6.0;

/// Publisher-style alignment line, drawn over a white halo so it reads on the white page in both themes and
/// stays visible where it lies on a pink margin guide or a cyan ruler guide.
const LINE: Color32 = Color32::from_rgb(214, 51, 160);
const HALO: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 230);

/// The key that places freely while dragging, named as the keyboard labels it.
pub(crate) fn free_key() -> &'static str {
    if cfg!(target_os = "macos") { "Option" } else { "Alt" }
}

/// What the live drag snapped to this frame.
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct SnapState {
    /// Added to the raw pointer offset: the move of the whole selection, the dragged edges of a resize, or the
    /// dragged corner of a drawing tool.
    pub delta: Vec2,
    /// The guide lines to draw, in page points.
    pub lines: Vec<(Orientation, f64)>,
}

/// The start of a drawing-tool drag: the corner it began from, in page points, snapped once when the drag began
/// (unless Alt was held), and the lines it snapped to, shown for the whole drag beside the dragged corner's.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DrawStart {
    pub origin: (f64, f64),
    pub lines: Vec<(Orientation, f64)>,
}

impl NewpubApp {
    /// Snaps the corner a drawing drag starts from (screen point `p`). Alt places it freely.
    pub(crate) fn snap_draw_start(&mut self, p: Pos2, alt: bool) -> DrawStart {
        let (x, y) = self.screen_to_page(p);
        let free = DrawStart { origin: (x, y), lines: Vec::new() };
        if alt {
            return free;
        }
        let tolerance = f64::from(SNAP_PX / self.zoom.max(0.01));
        match self.ask_snap(Rect::new(x, y, 0.0, 0.0), Vec::new(), tolerance) {
            Some((r, lines)) => DrawStart { origin: (r.x, r.y), lines },
            None => free,
        }
    }

    /// The corners a drawing tool has dragged out, in page points, both snapped: `(x0, y0)` where the drag began
    /// and `(x1, y1)` where the pointer is now, so the differences are negative for a line drawn leftwards or
    /// upwards. With Shift the dragged corner is constrained (`constrain_draw`). None unless a drawing drag is
    /// live.
    pub(crate) fn drawing_corners(&self) -> Option<(f64, f64, f64, f64)> {
        let start = self.drawing.as_ref()?;
        let (x0, y0) = start.origin;
        let (x, y) = self.screen_to_page(self.drag_now?);
        let (x1, y1) = if self.proportional {
            constrain_draw((x0, y0), (x - x0, y - y0), self.snap.delta, self.tool == Tool::Line)
        } else {
            (x + f64::from(self.snap.delta.x), y + f64::from(self.snap.delta.y))
        };
        Some((x0, y0, x1, y1))
    }

    /// Recomputes the snap of the live move, resize or drawing drag from the raw pointer offset. `moving` is
    /// already the raw offset when this is called; it is corrected in place. Alt bypasses snapping for as long as
    /// it is held.
    pub(crate) fn update_snap(&mut self, alt: bool) {
        self.snap = SnapState::default();
        if alt {
            return;
        }
        let tolerance = f64::from(SNAP_PX / self.zoom.max(0.01));
        if let Some(start) = &self.drawing {
            // The dragged corner of a new object: a point, so only its x and y snap, never a centre. A constrained
            // drag snaps its leading axis only; the other follows it.
            let Some(b) = self.drag_now else { return };
            let (x, y) = self.screen_to_page(b);
            let (snaps_x, snaps_y) = if self.proportional {
                draw_axes((x - start.origin.0, y - start.origin.1), self.tool == Tool::Line)
            } else {
                (true, true)
            };
            let Some((r, lines)) = self.ask_snap(Rect::new(x, y, 0.0, 0.0), Vec::new(), tolerance) else { return };
            self.snap = axis_snap(Vec2::new((r.x - x) as f32, (r.y - y) as f32), lines, snaps_x, snaps_y);
            return;
        }
        if self.tool != Tool::Select {
            return;
        }
        if let Some(m) = self.moving {
            // A press that barely moved commits nothing (see the release), so it must not snap onto a target.
            if m.length() <= 0.5 {
                return;
            }
            let Some(bounds) = self.selection_bounds() else { return };
            let proposed = Rect::new(bounds.x + f64::from(m.x), bounds.y + f64::from(m.y), bounds.w, bounds.h);
            let ignore = self.selection.clone();
            let Some((snapped, lines)) = self.ask_snap(proposed, ignore, tolerance) else { return };
            let d = Vec2::new((snapped.x - proposed.x) as f32, (snapped.y - proposed.y) as f32);
            if let Some(m) = self.moving.as_mut() {
                *m += d;
            }
            self.snap = SnapState { delta: d, lines };
        } else if let (Some((id, handle, orig)), Some(a), Some(b)) = (self.resizing, self.drag_start, self.drag_now) {
            // A rotated object's edges are not axis-aligned, so none of the page's targets apply to them.
            if self.live_resize_rotation().is_some() {
                return;
            }
            // Only the dragged edges snap: ask about a point at the dragged corner (or edge) and keep the axis
            // that the handle moves. The edge comes from the original rect plus the raw pointer offset, so a
            // handle dragged past the opposite edge still snaps the edge under the pointer.
            let d = (b - a) / self.zoom;
            // A proportional corner drag snaps its leading axis only: the other side is derived from it.
            let (snaps_x, snaps_y) = if self.proportional && aspect_defined(orig, handle) {
                match leading_axis(orig, handle, d) {
                    Axis::X => (true, false),
                    Axis::Y => (false, true),
                }
            } else {
                handle_axes(handle)
            };
            let (ex, ey) = dragged_corner(orig, handle, d);
            let probe = Rect::new(ex, ey, 0.0, 0.0);
            let Some((snapped, lines)) = self.ask_snap(probe, vec![id], tolerance) else { return };
            let delta = Vec2::new((snapped.x - probe.x) as f32, (snapped.y - probe.y) as f32);
            self.snap = axis_snap(delta, lines, snaps_x, snaps_y);
        }
    }

    fn ask_snap(
        &mut self,
        rect: Rect,
        ignore: Vec<newpub_engine::core::Id>,
        tolerance: f64,
    ) -> Option<(Rect, Vec<(Orientation, f64)>)> {
        let v = self.session.query(&Query::Snap { page: self.page, rect, ignore, tolerance: Some(tolerance) }).ok()?;
        let snapped: Rect = serde_json::from_value(v.get("rect")?.clone()).ok()?;
        let lines = v
            .get("lines")
            .and_then(|l| l.as_array())
            .map(|l| {
                l.iter()
                    .filter_map(|e| {
                        let pos = e.get("pos")?.as_f64()?;
                        let o = match e.get("orientation")?.as_str()? {
                            "vertical" => Orientation::Vertical,
                            "horizontal" => Orientation::Horizontal,
                            _ => return None,
                        };
                        Some((o, pos))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some((snapped, lines))
    }

    /// Bounding rect of the selected objects, in page points.
    pub(crate) fn selection_bounds(&self) -> Option<Rect> {
        let doc = self.session.doc();
        let mut it = self.selection.iter().filter_map(|id| doc.objects.get(id)).map(|o| o.rect);
        let first = it.next()?;
        Some(it.fold(first, |a, r| {
            let (x0, y0) = (a.x.min(r.x), a.y.min(r.y));
            let (x1, y1) = (a.right().max(r.right()), a.bottom().max(r.bottom()));
            Rect::new(x0, y0, x1 - x0, y1 - y0)
        }))
    }

    /// The rect the status bar reports: the live drawing, move or resize, else the selection.
    pub(crate) fn readout_rect(&self) -> Option<Rect> {
        if let Some((x0, y0, x1, y1)) = self.drawing_corners() {
            return Some(Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()));
        }
        if let Some((_, r)) = self.resize_preview() {
            return Some(r);
        }
        let b = self.selection_bounds()?;
        let m = self.moving.unwrap_or(Vec2::ZERO);
        Some(Rect::new(b.x + f64::from(m.x), b.y + f64::from(m.y), b.w, b.h))
    }

    /// Lines across the page for what the live drag snapped to (for a drawing tool, both corners).
    pub(crate) fn draw_snap_lines(&self, painter: &egui::Painter) {
        if self.drag_start.is_none() {
            return;
        }
        let doc = self.session.doc();
        let (w, h) = (doc.setup.width.0, doc.setup.height.0);
        let start_lines = self.drawing.iter().flat_map(|d| d.lines.iter());
        for (o, pos) in self.snap.lines.iter().chain(start_lines) {
            let (a, b): (Pos2, Pos2) = match o {
                Orientation::Vertical => (self.page_to_screen(*pos, 0.0), self.page_to_screen(*pos, h)),
                Orientation::Horizontal => (self.page_to_screen(0.0, *pos), self.page_to_screen(w, *pos)),
            };
            painter.line_segment([a, b], Stroke::new(3.0, HALO));
            painter.line_segment([a, b], Stroke::new(1.5, LINE));
        }
    }

    /// "x, y · w × h" in the display units, for the status bar. Picas read as the Format panel's "1p6".
    pub(crate) fn readout_text(&self, r: Rect) -> String {
        let u = self.view.units;
        let f = |pt: f64| match u {
            Units::Pi => {
                let picas = (pt / 12.0).trunc();
                format!("{}p{}", fmt_num(picas), fmt_num((pt - picas * 12.0).abs()))
            }
            _ => fmt_num(pt / crate::view::units_points(u)),
        };
        let unit = match u {
            Units::Pi => "",
            _ => crate::view::units_code(u),
        };
        format!("{}, {} · {} × {} {}", f(r.x), f(r.y), f(r.w), f(r.h), unit).trim_end().to_string()
    }
}

/// Which axes a resize handle moves (0 TL, 1 TR, 2 BL, 3 BR, 4 top, 5 bottom, 6 left, 7 right).
fn handle_axes(handle: usize) -> (bool, bool) {
    match handle {
        0..=3 => (true, true),
        4 | 5 => (false, true),
        _ => (true, false),
    }
}

/// A snap answer reduced to the axes that may move: the other axis's delta is dropped, and so is its line.
fn axis_snap(delta: Vec2, lines: Vec<(Orientation, f64)>, snaps_x: bool, snaps_y: bool) -> SnapState {
    let delta = Vec2::new(if snaps_x { delta.x } else { 0.0 }, if snaps_y { delta.y } else { 0.0 });
    let lines = lines
        .into_iter()
        .filter(|(o, _)| match o {
            Orientation::Vertical => snaps_x,
            Orientation::Horizontal => snaps_y,
        })
        .collect();
    SnapState { delta, lines }
}

/// The axis a constrained drag follows; the other side is derived from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    X,
    Y,
}

/// A corner handle of a rect whose proportions are defined: both sides at least 1 pt (a horizontal line's rect
/// has no aspect to keep). Edge handles are never proportional.
pub(crate) fn aspect_defined(orig: Rect, handle: usize) -> bool {
    handle <= 3 && orig.w >= 1.0 && orig.h >= 1.0
}

/// The corner opposite the dragged one, which a resize never moves.
fn anchor(orig: Rect, handle: usize) -> (f64, f64) {
    let ax = if matches!(handle, 0 | 2 | 6) { orig.right() } else { orig.x };
    let ay = if matches!(handle, 0 | 1 | 4) { orig.bottom() } else { orig.y };
    (ax, ay)
}

/// Where the dragged corner (or edge) of `orig` is after the raw pointer offset `d`, before any snap.
fn dragged_corner(orig: Rect, handle: usize, d: Vec2) -> (f64, f64) {
    let ex = (if matches!(handle, 0 | 2 | 6) { orig.x } else { orig.right() }) + f64::from(d.x);
    let ey = (if matches!(handle, 0 | 1 | 4) { orig.y } else { orig.bottom() }) + f64::from(d.y);
    (ex, ey)
}

/// The axis that leads a proportional corner resize: the one the pointer changed more, relative to the original
/// size, outwards or inwards (so a wide box pulled a little down and a lot right follows the pointer's x, and a
/// corner pulled straight back towards the box shrinks it). Decided from the raw offset, before any snap, so a
/// snap can never change it. Ties go to x.
pub(crate) fn leading_axis(orig: Rect, handle: usize, d: Vec2) -> Axis {
    let (ax, ay) = anchor(orig, handle);
    let (cx, cy) = dragged_corner(orig, handle, d);
    let change = |side: f64, len: f64| (side.abs() / len - 1.0).abs();
    if change(cy - ay, orig.h) > change(cx - ax, orig.w) { Axis::Y } else { Axis::X }
}

/// A proportional corner resize of `orig`: the anchor corner stays, the leading edge goes where the pointer (raw
/// offset `d`) plus the snap put it, and the other side follows the original aspect. Both sides stay at least
/// 1 pt. Dragged past the anchor, the rect shrinks to that minimum and grows out on the other side.
pub(crate) fn aspect_resize(orig: Rect, handle: usize, d: Vec2, snap_delta: Vec2) -> Rect {
    let (ax, ay) = anchor(orig, handle);
    let (mut cx, mut cy) = dragged_corner(orig, handle, d);
    let scale = match leading_axis(orig, handle, d) {
        Axis::X => {
            cx += f64::from(snap_delta.x);
            (cx - ax).abs() / orig.w
        }
        Axis::Y => {
            cy += f64::from(snap_delta.y);
            (cy - ay).abs() / orig.h
        }
    };
    let scale = scale.max(1.0 / orig.w).max(1.0 / orig.h);
    // The side of the anchor the corner is on, the leading edge as snapped (a snap may carry it across): the
    // pointer's, or the handle's own when it sits on the anchor.
    let side = |delta: f64, own: f64| if delta == 0.0 { own } else { delta.signum() };
    let gx = side(cx - ax, if matches!(handle, 0 | 2) { -1.0 } else { 1.0 });
    let gy = side(cy - ay, if matches!(handle, 0 | 1) { -1.0 } else { 1.0 });
    let (w, h) = (scale * orig.w, scale * orig.h);
    let (x1, y1) = (ax + gx * w, ay + gy * h);
    Rect::new(ax.min(x1), ay.min(y1), w, h)
}

/// A free resize of `orig` by `handle`: the dragged corner or edge moves by `d` (page points, snap included),
/// the opposite side stays, and each side stays at least 1 pt (a corner dragged past the opposite edge turns the
/// rect inside out and it is normalised).
pub(crate) fn free_resize(orig: Rect, handle: usize, d: Vec2) -> Rect {
    let (dx, dy) = (f64::from(d.x), f64::from(d.y));
    let (mut x0, mut y0, mut x1, mut y1) = (orig.x, orig.y, orig.right(), orig.bottom());
    match handle {
        0 => (x0, y0) = (x0 + dx, y0 + dy),
        1 => (x1, y0) = (x1 + dx, y0 + dy),
        2 => (x0, y1) = (x0 + dx, y1 + dy),
        3 => (x1, y1) = (x1 + dx, y1 + dy),
        4 => y0 += dy,
        5 => y1 += dy,
        6 => x0 += dx,
        _ => x1 += dx,
    }
    let (l, r) = (x0.min(x1), x0.max(x1));
    let (t, b) = (y0.min(y1), y0.max(y1));
    Rect::new(l, t, (r - l).max(1.0), (b - t).max(1.0))
}

/// The direction a Shift-constrained line drag takes: the nearest of the eight 45° steps from the raw offset.
/// `(true, false)` is horizontal, `(false, true)` vertical, `(true, true)` diagonal.
fn line_direction((dx, dy): (f64, f64)) -> (bool, bool) {
    let octant = (dy.atan2(dx) / std::f64::consts::FRAC_PI_4).round() as i32;
    match octant.rem_euclid(4) {
        0 => (true, false),
        2 => (false, true),
        _ => (true, true),
    }
}

/// Which axes the dragged corner of a constrained drawing drag snaps: the longer offset for a square or circle
/// (ties to x); for a line, the axis of its direction, or the longer offset again for a diagonal.
fn draw_axes((dx, dy): (f64, f64), line: bool) -> (bool, bool) {
    if line {
        match line_direction((dx, dy)) {
            (true, true) => {}
            dir => return dir,
        }
    }
    if dy.abs() > dx.abs() { (false, true) } else { (true, false) }
}

/// The dragged corner of a constrained drawing drag from `origin` with the raw offset `d` and the snap of its
/// leading axis: a square or circle (equal sides, the longer offset leads), or for a line one of the eight
/// 45° directions, with the length of the leading offset.
pub(crate) fn constrain_draw(origin: (f64, f64), d: (f64, f64), snap_delta: Vec2, line: bool) -> (f64, f64) {
    let (dx, dy) = d;
    let sign = |v: f64| if v < 0.0 { -1.0 } else { 1.0 };
    let (x_only, y_only) = if line { line_direction(d) } else { (true, true) };
    if line && (x_only, y_only) == (true, false) {
        return (origin.0 + dx + f64::from(snap_delta.x), origin.1);
    }
    if line && (x_only, y_only) == (false, true) {
        return (origin.0, origin.1 + dy + f64::from(snap_delta.y));
    }
    let side =
        if dy.abs() > dx.abs() { (dy + f64::from(snap_delta.y)).abs() } else { (dx + f64::from(snap_delta.x)).abs() };
    (origin.0 + sign(dx) * side, origin.1 + sign(dy) * side)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From every corner: the side that leads ends on the line it snapped to, the opposite corner stays and the
    /// proportions are kept.
    #[test]
    fn proportional_resize_lands_on_the_snapped_line() {
        let orig = Rect { x: 100.0, y: 100.0, w: 100.0, h: 50.0 };
        for (handle, out) in [(0, -1.0), (1, 1.0), (2, -1.0), (3, 1.0)] {
            let dx = 40.0 * out;
            for snap in [-3.0, 3.0] {
                let r = aspect_resize(orig, handle, Vec2::new(dx, 0.0), Vec2::new(snap, 0.0));
                let (ax, ay) = anchor(orig, handle);
                let (nx, ny) = anchor(r, handle);
                let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
                assert!(near(ax, nx) && near(ay, ny), "corner {handle}: the opposite corner moved: {r:?}");
                assert!(near(r.w, 2.0 * r.h), "corner {handle}: {r:?}");
                let edge = if out < 0.0 { r.x } else { r.right() };
                let want = if out < 0.0 { orig.x } else { orig.right() } + f64::from(dx + snap);
                assert!(near(edge, want), "corner {handle}: {edge} is not on the line at {want}");
            }
        }
    }
}
