//! UI-34: rotation on the canvas. A green handle on a stem above a selected object turns it about its centre
//! (Publisher's rotation handle); Shift constrains the angle to 15° steps. The selection outline and the eight
//! resize handles follow the object's rotation, the body is hit-tested in the object's own frame, and a resize
//! of a rotated object works in that frame with the anchor corner fixed on the page. The only document change
//! is one `SetObject { rotation }` on release (or one `SetObject { rect }` for a resize), so each drag is one
//! undo step. App only: no core, engine, io or `.npub` change.

use crate::{HANDLE_HIT, NewpubApp, Tool, snap_ui};
use egui::{Color32, Pos2, Stroke, Vec2};
use newpub_engine::core::{Affine, Id, Object, ObjectKind, Rect};

/// Distance of the rotation handle's centre above the frame's top edge, in screen px (independent of zoom).
const STEM_PX: f32 = 18.0;
/// Radius of the rotation handle.
const KNOB_R: f32 = 5.0;
/// The handle's green: readable on the white page in both themes (the dark palette's green is too pale there).
const ROTATE: Color32 = Color32::from_rgb(30, 142, 90);
/// Shift constrains the rotation to multiples of this many degrees (Publisher's rule).
const ANGLE_STEP: f64 = 15.0;
/// A rotation drag that changes the angle by no more than this sends nothing.
const MIN_CHANGE_DEG: f64 = 0.05;

/// Hover text of the live angle in the status bar.
pub(crate) const ROTATE_HOVER: &str = "The angle while you turn the object; hold Shift for 15° steps";

/// A live rotation-handle drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RotateStart {
    /// The object being turned.
    pub id: Id,
    /// Its rotation when the drag began.
    pub origin_deg: f64,
    /// The pointer's angle from the object's centre when the drag began, in degrees.
    pub start_angle: f64,
    /// Shift, read every frame: the live angle is a multiple of 15°.
    pub steps: bool,
}

/// Centre of a rect, in page points.
pub(crate) fn center(r: Rect) -> (f64, f64) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// `p` turned `deg` degrees clockwise about `c`.
pub(crate) fn rotate_point(c: (f64, f64), p: (f64, f64), deg: f64) -> (f64, f64) {
    if deg == 0.0 {
        return p;
    }
    let (dx, dy) = Affine::rotate(deg).apply(p.0 - c.0, p.1 - c.1);
    (c.0 + dx, c.1 + dy)
}

/// The rotation an object is drawn with: its own, except for a group, whose own rotation the renderer does not
/// apply (its children keep their page coordinates). The outline, the handles and the hit test all use this, so
/// they always agree with the page.
pub(crate) fn drawn_rotation(o: &Object) -> f64 {
    if matches!(o.kind, ObjectKind::Group { .. }) { 0.0 } else { o.rotation }
}

/// A page point in the object's own, unrotated frame: the coordinates `o.rect` is given in. Flips are not
/// involved: the renderer flips about the centre inside the rotation, which maps the rect onto itself.
pub(crate) fn local_point(o: &Object, x: f64, y: f64) -> (f64, f64) {
    rotate_point(center(o.rect), (x, y), -drawn_rotation(o))
}

/// The four corners of `r` turned by `deg`, in polygon order (TL, TR, BR, BL).
pub(crate) fn rotated_corners(r: Rect, deg: f64) -> [(f64, f64); 4] {
    let c = center(r);
    [(r.x, r.y), (r.right(), r.y), (r.right(), r.bottom()), (r.x, r.bottom())].map(|p| rotate_point(c, p, deg))
}

/// The eight resize handles of `r` turned by `deg`, in handle-index order (0 TL, 1 TR, 2 BL, 3 BR, 4 top,
/// 5 bottom, 6 left, 7 right).
pub(crate) fn handle_positions(r: Rect, deg: f64) -> [(f64, f64); 8] {
    let c = center(r);
    [
        (r.x, r.y),
        (r.right(), r.y),
        (r.x, r.bottom()),
        (r.right(), r.bottom()),
        (c.0, r.y),
        (c.0, r.bottom()),
        (r.x, c.1),
        (r.right(), c.1),
    ]
    .map(|p| rotate_point(c, p, deg))
}

/// The pointer's angle from `c`, in degrees clockwise from the positive x axis (y down).
pub(crate) fn pointer_angle(c: (f64, f64), p: (f64, f64)) -> f64 {
    (p.1 - c.1).atan2(p.0 - c.0).to_degrees()
}

/// An angle in `[0, 360)`.
pub(crate) fn normalize_deg(d: f64) -> f64 {
    let v = d.rem_euclid(360.0);
    if (v - 360.0).abs() < 1e-9 { 0.0 } else { v }
}

/// The nearest multiple of 15°, in `[0, 360)`.
pub(crate) fn snap_angle(d: f64) -> f64 {
    normalize_deg((d / ANGLE_STEP).round() * ANGLE_STEP)
}

/// Whether two angles differ by more than the threshold along the shorter arc (359.98° and 0.01° do not).
pub(crate) fn angle_changed(a: f64, b: f64) -> bool {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d) > MIN_CHANGE_DEG
}

/// A resize of the rotated `orig` (turned by `deg`) by `handle`, from the raw page-space pointer offset `d`:
/// the offset is turned into the object's frame, the usual edge or corner rule applies there, and the result is
/// placed so the anchor corner (the one opposite the handle) keeps its page position. The centre moves.
pub(crate) fn rotated_resize(orig: Rect, deg: f64, handle: usize, d: Vec2, proportional: bool) -> Rect {
    let (lx, ly) = Affine::rotate(-deg).apply(f64::from(d.x), f64::from(d.y));
    let local = Vec2::new(lx as f32, ly as f32);
    let new_local = if proportional && snap_ui::aspect_defined(orig, handle) {
        snap_ui::aspect_resize(orig, handle, local, Vec2::ZERO)
    } else {
        snap_ui::free_resize(orig, handle, local)
    };
    // The new centre, as seen from the old one, turns with the object: the anchor corner then lands where it was.
    let (cx, cy) = rotate_point(center(orig), center(new_local), deg);
    Rect::new(cx - new_local.w / 2.0, cy - new_local.h / 2.0, new_local.w, new_local.h)
}

impl NewpubApp {
    /// The one object whose rotation handle is shown: a single selected, unlocked object that is not a group (the
    /// renderer ignores a group's own rotation) and is not being edited. Locked objects refuse geometry changes.
    pub(crate) fn rotation_handle_target(&self) -> Option<Id> {
        if self.tool != Tool::Select {
            return None;
        }
        let [id] = self.selection[..] else { return None };
        let o = self.session.doc().objects.get(&id)?;
        if self.is_locked(o) || matches!(o.kind, ObjectKind::Group { .. }) || self.caret.is_some_and(|c| c.frame == id)
        {
            return None;
        }
        Some(id)
    }

    /// Screen positions of the eight resize handles of `r` turned by `deg`, in handle-index order.
    pub(crate) fn screen_handles(&self, r: Rect, deg: f64) -> [Pos2; 8] {
        handle_positions(r, deg).map(|(x, y)| self.page_to_screen(x, y))
    }

    /// Screen position of the rotation handle: a fixed distance beyond the frame's top-centre, away from the
    /// centre, so it stays outside the object at every zoom.
    pub(crate) fn rotation_knob(&self, r: Rect, deg: f64) -> Pos2 {
        let c = center(r);
        let (tx, ty) = rotate_point(c, (c.0, r.y), deg);
        let (t, cs) = (self.page_to_screen(tx, ty), self.page_to_screen(c.0, c.1));
        let dir = t - cs;
        let dir = if dir.length() > 1e-3 { dir.normalized() } else { Vec2::new(0.0, -1.0) };
        t + dir * STEM_PX
    }

    /// The object whose rotation handle is under a screen position.
    pub(crate) fn rotation_handle_at(&self, p: Pos2) -> Option<Id> {
        let id = self.rotation_handle_target()?;
        let o = self.session.doc().objects.get(&id)?;
        (self.rotation_knob(o.rect, o.rotation).distance(p) <= HANDLE_HIT).then_some(id)
    }

    /// The rotation of the object being resized, when it is not 0: such a resize works in the object's own frame
    /// and never snaps (the one rule `resize_preview` and `update_snap` share).
    pub(crate) fn live_resize_rotation(&self) -> Option<f64> {
        let (id, _, _) = self.resizing?;
        let deg = drawn_rotation(self.session.doc().objects.get(&id)?);
        (deg != 0.0).then_some(deg)
    }

    /// The live angle of a rotation drag, in `[0, 360)`: the pointer's turn about the centre since the press,
    /// added to the original rotation; a multiple of 15° while Shift is held. None without a rotation drag.
    pub(crate) fn live_rotation(&self) -> Option<f64> {
        let s = self.rotating?;
        let b = self.drag_now?;
        let o = self.session.doc().objects.get(&s.id)?;
        let (x, y) = self.screen_to_page(b);
        let raw = normalize_deg(s.origin_deg + pointer_angle(center(o.rect), (x, y)) - s.start_angle);
        Some(if s.steps { snap_angle(raw) } else { raw })
    }

    /// The rotation the canvas draws for an object: the live angle while it is being turned, else the one it is
    /// drawn with.
    pub(crate) fn shown_rotation(&self, id: Id, o: &Object) -> f64 {
        match self.rotating {
            Some(s) if s.id == id => self.live_rotation().unwrap_or(o.rotation),
            _ => drawn_rotation(o),
        }
    }

    /// The frame the canvas shows for an object right now: the live resize's rect or its own, shifted by the live
    /// move, at the shown rotation. What the painter draws and the `view` query reports.
    pub(crate) fn shown_frame(&self, id: Id, o: &Object) -> (Rect, f64) {
        let r = match self.resize_preview() {
            Some((rid, r)) if rid == id => r,
            _ => o.rect,
        };
        let m = self.moving.unwrap_or(Vec2::ZERO);
        let r = Rect::new(r.x + f64::from(m.x), r.y + f64::from(m.y), r.w, r.h);
        (r, self.shown_rotation(id, o))
    }

    /// The handle and its stem, drawn after the resize handles.
    pub(crate) fn draw_rotation_handle(&self, painter: &egui::Painter, r: Rect, deg: f64) {
        let c = center(r);
        let (tx, ty) = rotate_point(c, (c.0, r.y), deg);
        let top = self.page_to_screen(tx, ty);
        let knob = self.rotation_knob(r, deg);
        painter.line_segment([top, knob], Stroke::new(1.5, ROTATE));
        painter.circle_filled(knob, KNOB_R, ROTATE);
        painter.circle_stroke(knob, KNOB_R, Stroke::new(1.5, Color32::WHITE));
    }

    /// Starts a rotation drag from a press on the handle at `p`; false when the press is not on it.
    pub(crate) fn start_rotation(&mut self, p: Pos2, shift: bool) -> bool {
        let Some(id) = self.rotation_handle_at(p) else { return false };
        let Some(o) = self.session.doc().objects.get(&id) else { return false };
        let (x, y) = self.screen_to_page(p);
        self.rotating = Some(RotateStart {
            id,
            origin_deg: o.rotation,
            start_angle: pointer_angle(center(o.rect), (x, y)),
            steps: shift,
        });
        true
    }

    /// Ends a rotation drag: one `SetObject { rotation }` when the angle changed, nothing otherwise.
    pub(crate) fn finish_rotation(&mut self) {
        let Some(start) = self.rotating else { return };
        let new = self.live_rotation();
        self.rotating = None;
        if let Some(new) = new
            && angle_changed(new, start.origin_deg)
        {
            let patch = newpub_engine::core::ObjectPatch { rotation: Some(new), ..Default::default() };
            self.act(newpub_engine::core::Command::SetObject { id: start.id, patch });
        }
    }

    /// Escape while a Select-tool move, resize or rotation is live drops the gesture and keeps the selection
    /// (egui ends the drag in the same frame, and the release then commits nothing). True when it did.
    pub(crate) fn cancel_gesture(&mut self) -> bool {
        if self.drag_start.is_some() && (self.moving.is_some() || self.resizing.is_some() || self.rotating.is_some()) {
            self.reset_gesture();
            return true;
        }
        false
    }

    /// What the `view` query reports about the handles: the page positions of the eight resize handles (handle
    /// order) and of the rotation handle, as they are shown right now (the live preview while a drag is on), for
    /// the object the rotation handle is shown for; null otherwise.
    pub(crate) fn rotate_view(&self, v: &mut serde_json::Value) {
        v["rotating"] = self.live_rotation().into();
        let target = self
            .rotation_handle_target()
            .and_then(|id| self.session.doc().objects.get(&id).map(|o| self.shown_frame(id, o)));
        v["handles"] = target
            .map(|(r, deg)| serde_json::json!(handle_positions(r, deg).map(|(x, y)| [x, y])))
            .unwrap_or(serde_json::Value::Null);
        v["rotation_handle"] = target
            .map(|(r, deg)| {
                let (x, y) = self.screen_to_page(self.rotation_knob(r, deg));
                serde_json::json!([x, y])
            })
            .unwrap_or(serde_json::Value::Null);
    }
}
