//! The pointer's shape over the canvas: what a press or the live drag would do, in the order the presses are
//! decided (`handle_canvas_input`), so the cursor never promises one gesture while the press starts another.

use egui::{CursorIcon, Pos2};
use newpub_engine::core::Orientation;

use crate::{NewpubApp, Tool, rotate_ui};

/// Outward direction of each resize handle (0 TL, 1 TR, 2 BL, 3 BR, 4 top, 5 bottom, 6 left, 7 right) on an
/// unrotated frame, in degrees clockwise from the right, as `rotate_ui` measures angles.
const HANDLE_DEG: [f64; 8] = [225.0, 315.0, 135.0, 45.0, 270.0, 90.0, 180.0, 0.0];

/// The double-headed arrow for a resize handle of a frame turned by `deg`: the handle's direction turns with
/// the object and is rounded to the nearest of the four arrows the cursor set has.
pub(crate) fn resize_cursor(handle: usize, deg: f64) -> CursorIcon {
    let dir = (HANDLE_DEG[handle.min(7)] + deg).rem_euclid(180.0);
    match ((dir / 45.0).round() as i64).rem_euclid(4) {
        0 => CursorIcon::ResizeHorizontal,
        1 => CursorIcon::ResizeNwSe,
        2 => CursorIcon::ResizeVertical,
        _ => CursorIcon::ResizeNeSw,
    }
}

/// The arrow for dragging a guide across the page.
pub(crate) fn guide_cursor(orientation: Orientation) -> CursorIcon {
    match orientation {
        Orientation::Horizontal => CursorIcon::ResizeVertical,
        Orientation::Vertical => CursorIcon::ResizeHorizontal,
    }
}

impl NewpubApp {
    /// Sets the canvas cursor for this frame. `press` is where the primary button went down, if it is down.
    pub(crate) fn set_canvas_cursor(&self, resp: &egui::Response, press: Option<Pos2>) {
        if let Some(icon) = self.canvas_cursor(resp.hover_pos(), press) {
            resp.ctx.set_cursor_icon(icon);
        }
    }

    /// The cursor for the live gesture, else for what a press at `hover` would start; None leaves the arrow.
    fn canvas_cursor(&self, hover: Option<Pos2>, press: Option<Pos2>) -> Option<CursorIcon> {
        if let Some(live) = self.gesture_cursor(press) {
            return Some(live);
        }
        let p = hover?;
        if self.view.link_from.is_some() {
            return Some(CursorIcon::Alias);
        }
        if self.tool != Tool::Select {
            return Some(CursorIcon::Crosshair);
        }
        if self.rotation_handle_at(p).is_some() {
            return Some(CursorIcon::Grab);
        }
        if let Some((id, handle, _)) = self.handle_at(p) {
            let o = self.session.doc().objects.get(&id)?;
            return Some(resize_cursor(handle, rotate_ui::drawn_rotation(o)));
        }
        let (x, y) = self.screen_to_page(p);
        match self.hit(x, y) {
            Some(id) => {
                // Over the text being edited a press places the caret and a drag selects text. A selected box
                // that is not being edited is moved by a drag (a click still places the caret), so it shows the
                // move arrow.
                if self.editing_frame() == Some(id) && self.editable_at(id, x, y).is_some() {
                    return Some(CursorIcon::Text);
                }
                let o = self.session.doc().objects.get(&id)?;
                // A locked object can be selected but not moved: the plain arrow says so.
                (!self.is_locked(o)).then_some(CursorIcon::Move)
            }
            None => self.guide_at(p).map(|g| guide_cursor(g.orientation)),
        }
    }

    /// The cursor while a drag is live: the gesture the press started.
    fn gesture_cursor(&self, press: Option<Pos2>) -> Option<CursorIcon> {
        if self.rotating.is_some() {
            return Some(CursorIcon::Grabbing);
        }
        if let Some((id, handle, _)) = self.resizing {
            let o = self.session.doc().objects.get(&id)?;
            return Some(resize_cursor(handle, rotate_ui::drawn_rotation(o)));
        }
        if self.moving.is_some() {
            return Some(CursorIcon::Grabbing);
        }
        if self.drawing.is_some() || self.marquee.is_some() {
            return Some(CursorIcon::Crosshair);
        }
        if let Some(d) = self.view.guide_drag {
            return Some(guide_cursor(d.orientation));
        }
        // A press inside the text being edited places the caret and selects as it is dragged: the text path
        // takes a press with the Select tool that is on no handle (`handle_canvas_input`).
        let p = press?;
        if self.tool != Tool::Select || self.handle_at(p).is_some() || self.rotation_handle_at(p).is_some() {
            return None;
        }
        let holder = self.editing_frame()?;
        let (x, y) = self.screen_to_page(p);
        self.editable_at(holder, x, y).map(|_| CursorIcon::Text)
    }
}

#[cfg(test)]
mod tests {
    use super::resize_cursor;
    use egui::CursorIcon::*;

    #[test]
    fn upright_handles() {
        assert_eq!(resize_cursor(0, 0.0), ResizeNwSe, "top-left");
        assert_eq!(resize_cursor(3, 0.0), ResizeNwSe, "bottom-right");
        assert_eq!(resize_cursor(1, 0.0), ResizeNeSw, "top-right");
        assert_eq!(resize_cursor(2, 0.0), ResizeNeSw, "bottom-left");
        assert_eq!(resize_cursor(4, 0.0), ResizeVertical, "top");
        assert_eq!(resize_cursor(5, 0.0), ResizeVertical, "bottom");
        assert_eq!(resize_cursor(6, 0.0), ResizeHorizontal, "left");
        assert_eq!(resize_cursor(7, 0.0), ResizeHorizontal, "right");
    }

    #[test]
    fn handles_turn_with_the_object() {
        // A quarter turn swaps the edge arrows and the two diagonals.
        assert_eq!(resize_cursor(4, 90.0), ResizeHorizontal);
        assert_eq!(resize_cursor(7, 90.0), ResizeVertical);
        assert_eq!(resize_cursor(0, 90.0), ResizeNeSw);
        assert_eq!(resize_cursor(1, 90.0), ResizeNwSe);
        // 45° puts the top edge on a diagonal and turns the top-left corner to point straight up.
        assert_eq!(resize_cursor(4, 45.0), ResizeNeSw);
        assert_eq!(resize_cursor(0, 45.0), ResizeVertical);
        assert_eq!(resize_cursor(6, 45.0), ResizeNwSe);
        // A half turn or a small tilt changes nothing.
        assert_eq!(resize_cursor(3, 180.0), ResizeNwSe);
        assert_eq!(resize_cursor(6, 350.0), ResizeHorizontal);
        assert_eq!(resize_cursor(6, -20.0), ResizeHorizontal);
    }
}
