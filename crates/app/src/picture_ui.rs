//! UI-35: pictures into picture frames. A template's empty picture frame (a placeholder) is filled, not
//! covered: Insert › Picture with the placeholder selected, a double-click on it, a file dropped on it and the
//! Picture card's "Choose Picture" all put the picture into that frame, which keeps its size and place (the engine
//! fills it and clears a decorative mark, Publisher's rule). A frame that already holds a picture gets "Change
//! Picture" and the same double-click. App only: no core, io or `.npub` change.

use crate::{Dialog, NewpubApp};
use newpub_engine::SessionAction;
use newpub_engine::core::{Id, Length, ObjectKind};

/// Hover text of the Picture card's button for an empty frame.
pub(crate) const CHOOSE_HOVER: &str = "Put a picture into this frame; it keeps its size and place";
/// Hover text of the Picture card's button for a frame that holds a picture.
pub(crate) const CHANGE_HOVER: &str = "Replace the picture; the frame keeps its size and place";

impl NewpubApp {
    /// Whether `id` is a picture frame that can take a picture right now: on the current page (the selection
    /// stays on the page being viewed), shown (not hidden, not on a hidden layer) and unlocked (its own lock or
    /// its layer's, the rule the marquee uses), with or without a picture.
    pub(crate) fn takes_picture(&self, id: Id) -> bool {
        let doc = self.session.doc();
        let on_page = doc.pages.get(self.page).is_some_and(|p| p.objects.contains(&id));
        let Some(o) = doc.objects.get(&id) else { return false };
        let layer = o.layer.and_then(|l| doc.layers.iter().find(|x| x.id == l));
        let shown = !o.hidden && layer.is_none_or(|l| l.visible);
        let locked = o.locked || layer.is_some_and(|l| l.locked);
        on_page && shown && !locked && matches!(o.kind, ObjectKind::Image(_))
    }

    /// Whether `id` is an empty picture frame (a placeholder) that can take a picture.
    fn empty_picture_frame(&self, id: Id) -> bool {
        self.takes_picture(id)
            && self
                .session
                .doc()
                .objects
                .get(&id)
                .is_some_and(|o| matches!(&o.kind, ObjectKind::Image(img) if img.asset.is_none()))
    }

    /// The frame Insert › Picture fills right now: the one selected empty picture frame. A frame that holds a
    /// picture is not replaced from the ribbon (Publisher places a new picture then); "Change Picture" and a
    /// double-click do that on purpose.
    pub(crate) fn picture_target(&self) -> Option<Id> {
        let [id] = self.selection[..] else { return None };
        self.empty_picture_frame(id).then_some(id)
    }

    /// The empty picture frame under a page point, for a dropped file (the frame under the pointer, whether or
    /// not it is selected).
    pub(crate) fn empty_picture_frame_at(&self, x: f64, y: f64) -> Option<Id> {
        self.hit(x, y).filter(|id| self.empty_picture_frame(*id))
    }

    /// Opens the Insert Picture dialog, aimed at `into` (a picture frame) or at a new frame on the page.
    pub(crate) fn open_picture_dialog(&mut self, into: Option<Id>) {
        self.dialog = Dialog::InsertPicture { path: String::new(), into: into.filter(|id| self.takes_picture(*id)) };
    }

    /// Places the picture file at `path`: into the frame `into` when it still can take a picture (the frame keeps
    /// its size and place; the engine fills it and clears a decorative mark, one undo step), else as a new frame
    /// on the current page with its top-left corner at `at`, or centred. Selects the frame that holds the picture.
    /// True on success; on failure `act` has put the error in the status bar.
    pub(crate) fn place_picture(&mut self, path: String, into: Option<Id>, at: Option<(f64, f64)>) -> bool {
        let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let into = into.filter(|id| self.takes_picture(*id));
        let a = SessionAction::InsertPicture {
            path,
            page: into.is_none().then_some(self.page),
            x: at.filter(|_| into.is_none()).map(|a| Length(a.0)),
            y: at.filter(|_| into.is_none()).map(|a| Length(a.1)),
            width: None,
            height: None,
            into,
            link: false,
        };
        let Some(o) = self.act(a) else { return false };
        self.end_text_edit();
        self.selection = o.created.first().copied().into_iter().collect();
        self.status = match into {
            Some(_) => format!("Placed {name} into the picture frame"),
            None => format!("Placed {name}"),
        };
        true
    }

    /// What the `view` query reports: `picture_target`, the frame Insert › Picture would fill right now (null for
    /// a new frame), and `picture_dialog`, the open Insert Picture dialog's target (`{"into": id}` or
    /// `{"into": null}` for a new frame; null while the dialog is closed).
    pub(crate) fn picture_view(&self, v: &mut serde_json::Value) {
        v["picture_target"] = serde_json::json!(self.picture_target());
        v["picture_dialog"] = match &self.dialog {
            Dialog::InsertPicture { into, .. } => serde_json::json!({ "into": into }),
            _ => serde_json::Value::Null,
        };
    }
}
