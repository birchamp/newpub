//! Clipboard and object commands shared by shortcuts and the canvas context menu (UI-15): cut, copy and paste of
//! text (through the OS clipboard) and of objects (through the session clipboard), select all, group, ungroup.

use crate::NewpubApp;
use newpub_engine::SessionAction;
use newpub_engine::core::{CharAttrs, Command, Id, Link, Rect};

/// Text copied in this window: as the OS clipboard has it, and its runs with their formatting.
pub(crate) struct RichText {
    plain: String,
    runs: Vec<(String, CharAttrs)>,
}

/// The visible characters of a text, to tell whether two forms of it say the same.
fn letters(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().filter(|c| c.is_alphanumeric())
}

impl NewpubApp {
    /// Copy (or cut) the selected text while editing, else the selected objects.
    pub(crate) fn copy(&mut self, ctx: &egui::Context, cut: bool) {
        if let Some(frame) = self.edit_target().filter(|f| self.caret_in(*f).is_some()) {
            if let Some(text) = self.selected_text() {
                self.clip_text = Some(RichText { plain: text.clone(), runs: self.selected_runs() });
                ctx.copy_text(text);
                self.clip_objects = None;
                if cut {
                    self.delete_at_caret(frame, false);
                }
            }
            return;
        }
        let ids = self.selection.clone();
        if ids.is_empty() {
            return;
        }
        let action = if cut {
            SessionAction::CutObjects { ids: ids.clone() }
        } else {
            SessionAction::CopyObjects { ids: ids.clone() }
        };
        if self.act(action).is_some() {
            // The OS clipboard gets a marker, so a later paste knows nothing else was copied since.
            let marker = format!("newpub: {} object{}", ids.len(), if ids.len() == 1 { "" } else { "s" });
            ctx.copy_text(marker.clone());
            self.clip_objects = Some(marker);
            if cut {
                self.selection.clear();
            }
            let n = ids.len();
            self.status = format!("{} {n} object{}", if cut { "Cut" } else { "Copied" }, if n == 1 { "" } else { "s" });
        }
    }

    /// The runs of the selected text with their own formatting.
    fn selected_runs(&self) -> Vec<(String, CharAttrs)> {
        let Some(c) = self.caret.filter(|c| c.has_selection()) else { return vec![] };
        let Some(story) = self.story_id(c.frame).and_then(|s| self.session.doc().story(s).ok()) else { return vec![] };
        let sel = c.range();
        story
            .runs()
            .map(|(r, a)| (r.start.max(sel.start)..r.end.min(sel.end), a))
            .filter(|(r, _)| r.start < r.end)
            .map(|(r, a)| (story.slice(r).to_string(), a.clone()))
            .collect()
    }

    /// The formatted runs of the clipboard whose plain text is `text`: copied here, or HTML from another program.
    fn formatted(&mut self, text: &str) -> Option<Vec<(String, CharAttrs)>> {
        if let Some(own) = &self.clip_text
            && own.plain.replace("\r\n", "\n") == text
        {
            let styles = &self.session.doc().styles.chars;
            let mut runs = own.runs.clone();
            for (_, a) in &mut runs {
                // What only the publication it was copied from has.
                a.style = a.style.filter(|s| styles.contains_key(s));
                a.link = a.link.take().filter(|l| !matches!(l, Link::Page(_)));
            }
            return Some(runs);
        }
        let runs = crate::html_paste::runs_of(&self.clipboard_html.as_mut()?()?);
        // The clipboard may have changed since: the HTML must say what the text says.
        letters(&runs.iter().map(|r| r.0.as_str()).collect::<String>()).eq(letters(text)).then_some(runs)
    }

    /// Puts formatted runs in at the caret (in place of the selection), as one undo step.
    fn paste_runs(&mut self, frame: Id, runs: Vec<(String, CharAttrs)>) {
        let (Some(c), Some(target)) = (self.caret_in(frame), self.story_id(frame)) else { return };
        let here = self.session.doc().story(target).map(|s| s.typing_attrs_at(c.pos)).unwrap_or_default();
        let base = self.pending_format().cloned().unwrap_or(here);
        let r = c.range();
        let mut at = r.start;
        self.act(SessionAction::BeginGroup);
        if c.has_selection() {
            self.act(Command::DeleteText { target, start: r.start, end: r.end });
        }
        for (text, run) in runs {
            let mut attrs = base.clone();
            attrs.overlay(&run);
            let n = text.chars().count();
            if self.act(Command::InsertText { target, at: Some(at), text, attrs: Some(attrs) }).is_none() {
                break;
            }
            at += n;
        }
        self.act(SessionAction::EndGroup);
        self.place_caret(c.frame, at, false);
    }

    /// Asks the system for the clipboard; its answer comes back as a paste (`plain` without formatting).
    fn request_paste(&mut self, ctx: &egui::Context, plain: bool) {
        self.paste_plain = plain;
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }

    /// Paste: text into the edited story at the caret, with its bold, italic, underline and paragraphs unless
    /// `plain`; objects from the session clipboard; otherwise plain text
    /// from the OS clipboard becomes a new text box. `os_text` is the OS clipboard text when the platform sent it.
    pub(crate) fn paste(&mut self, os_text: Option<&str>, plain: bool) {
        if let Some(frame) = self.edit_target().filter(|f| self.caret_in(*f).is_some()) {
            if let Some(t) = os_text.filter(|t| !t.is_empty()) {
                let t = t.replace("\r\n", "\n");
                match self.formatted(&t).filter(|_| !plain) {
                    Some(runs) => self.paste_runs(frame, runs),
                    None => self.type_at_caret(frame, &t),
                }
            }
            return;
        }
        let ours = match (os_text, &self.clip_objects) {
            (None, _) => true,
            (Some(t), Some(marker)) => t == marker,
            (Some(_), None) => false,
        };
        if ours {
            let page = Some(self.page);
            if let Some(o) = self.act(SessionAction::PasteObjects { page, x: None, y: None }) {
                self.selection = o.created;
                self.caret = None;
            }
            return;
        }
        let Some(text) = os_text.filter(|t| !t.trim().is_empty()) else { return };
        // A new text box in the middle of the margins holding the pasted text.
        let d = self.session.doc();
        let (t, b, l, r) = d.page_margins(self.page);
        let (w, h) = (d.setup.width.0 - l - r, d.setup.height.0 - t - b);
        let rect = Rect::new(l + w * 0.15, t + h * 0.3, w * 0.7, h * 0.25);
        let page = Some(self.page);
        if let Some(id) = self
            .act(Command::AddTextFrame { page, master: None, rect, columns: None, gutter: None })
            .and_then(|o| o.created.first().copied())
        {
            let text = text.replace("\r\n", "\n");
            match self.formatted(&text).filter(|_| !plain) {
                Some(runs) => {
                    self.place_caret(id, 0, false);
                    self.paste_runs(id, runs);
                    self.end_text_edit();
                }
                None => {
                    self.act(Command::InsertText { target: id, at: None, text, attrs: None });
                }
            }
            self.selection = vec![id];
        }
    }

    /// Select all: the whole story while editing, else every object on the page.
    pub(crate) fn select_all(&mut self) {
        if let Some(frame) = self.edit_target().filter(|f| self.caret_in(*f).is_some()) {
            let len = self.story_id(frame).and_then(|s| self.session.doc().story(s).ok()).map(|s| s.len());
            if let (Some(len), Some(c)) = (len, self.caret.as_mut()) {
                c.anchor = 0;
                c.pos = len;
            }
            return;
        }
        self.caret = None;
        self.selection = self.session.doc().pages.get(self.page).map(|p| p.objects.clone()).unwrap_or_default();
    }

    pub(crate) fn group_selection(&mut self) {
        if self.selection.len() < 2 {
            return;
        }
        let ids = self.selection.clone();
        if let Some(o) = self.act(Command::Group { ids }) {
            self.selection = o.created;
        }
    }

    pub(crate) fn ungroup_selection(&mut self) {
        let Some(id) = self.selection.first().copied() else { return };
        if let Some(o) = self.act(Command::Ungroup { id }) {
            self.selection = o.created;
        }
    }

    /// Cmd+B / Cmd+I / Cmd+U while editing: the Text card's Bold, Italic or Underline button on the selection (or
    /// the story): on for all of it unless it is on everywhere, then off.
    pub(crate) fn toggle_char_style(&mut self, key: egui::Key) {
        use crate::format_state::CharToggle;
        let Some(frame) = self.edit_target() else { return };
        let toggle = match key {
            egui::Key::B => CharToggle::Bold,
            egui::Key::I => CharToggle::Italic,
            _ => CharToggle::Underline,
        };
        self.toggle_char(frame, toggle);
    }
}

impl NewpubApp {
    /// Right-click menu of the canvas.
    pub(crate) fn canvas_menu(&mut self, ui: &mut egui::Ui) {
        use crate::{icons as ic, widgets::small_button};
        let ctx = ui.ctx().clone();
        let has = !self.selection.is_empty();
        let editing = self.edit_target().filter(|f| self.caret_in(*f).is_some()).is_some();
        let mut close = false;
        if small_button(ui, ic::SCISSORS, "Cut", false, has).clicked() {
            self.copy(&ctx, true);
            close = true;
        }
        if small_button(ui, ic::COPY, "Copy", false, has).clicked() {
            self.copy(&ctx, false);
            close = true;
        }
        if small_button(ui, ic::CLIPBOARD, "Paste", false, true).clicked() {
            // Objects copied here are the session's; anything else is the system's to hand over.
            if editing || self.clip_objects.is_none() {
                self.request_paste(&ctx, false)
            } else {
                self.paste(None, false)
            }
            close = true;
        }
        if editing && small_button(ui, ic::CLIPBOARD_TEXT, "Paste as Plain Text", false, true).clicked() {
            self.request_paste(&ctx, true);
            close = true;
        }
        // The Text flow entries of the one selected text box (UI-30): the right-click handler has already made
        // the box under the pointer the selection.
        let only = if self.selection.len() == 1 { self.selection.first().copied() } else { None };
        let flow_box = only.filter(|id| self.text_flow_state(*id).is_some());
        if !editing {
            if small_button(ui, ic::COPY_SIMPLE, "Duplicate", false, has).clicked() {
                self.duplicate_selection();
                close = true;
            }
            if let Some(id) = flow_box {
                ui.separator();
                close |= self.text_flow_menu(ui, id);
            }
            ui.separator();
            if small_button(ui, ic::STACK_PLUS, "Bring to Front", false, has).clicked() {
                self.reorder(newpub_engine::core::ZOp::Front);
                close = true;
            }
            if small_button(ui, ic::STACK_MINUS, "Send to Back", false, has).clicked() {
                self.reorder(newpub_engine::core::ZOp::Back);
                close = true;
            }
            if self.selection.len() >= 2 && small_button(ui, ic::SELECTION_PLUS, "Group", false, true).clicked() {
                self.group_selection();
                close = true;
            }
            let grouped = self.selection.len() == 1
                && self
                    .selection
                    .first()
                    .and_then(|id| self.session.doc().objects.get(id))
                    .is_some_and(|o| matches!(o.kind, newpub_engine::core::ObjectKind::Group { .. }));
            if grouped && small_button(ui, ic::SELECTION_SLASH, "Ungroup", false, true).clicked() {
                self.ungroup_selection();
                close = true;
            }
            ui.separator();
            if small_button(ui, ic::SELECTION_ALL, "Select All", false, true).clicked() {
                self.select_all();
                close = true;
            }
            if has && small_button(ui, ic::TRASH, "Delete", false, true).clicked() {
                let ids = std::mem::take(&mut self.selection);
                self.act(Command::DeleteObjects { ids });
                close = true;
            }
        } else {
            if small_button(ui, ic::SELECTION_ALL, "Select All Text", false, true).clicked() {
                self.select_all();
                close = true;
            }
            if let Some(id) = flow_box {
                ui.separator();
                close |= self.text_flow_menu(ui, id);
            }
        }
        if close {
            ui.close();
        }
    }
}
