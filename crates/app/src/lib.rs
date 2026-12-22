//! newpub-app: the egui desktop application. A thin view over [`Session`]: every gesture
//! becomes an [`Action`], every displayed fact comes from the session.

mod a11y;
mod agent;
mod checker;
mod clipboard;
mod dup;
mod files;
mod flow_ui;
mod format_state;
mod freeform;
mod guard;
mod guides_ui;
mod hands;
mod html_paste;
mod icons;
mod inspector;
mod pages;
mod pane;
mod picker;
mod picture_ui;
mod print;
mod recent;
mod recovery;
mod rotate_ui;
mod snap_ui;
pub use recent::config_dir;
mod sheets;
mod shell;
mod styles_ui;
mod table_ui;
mod tabs;
mod text_edit;
pub mod theme;
mod view;
mod widgets;

use egui::{Color32, Pos2, Rect as ERect, Stroke, TextureHandle, Vec2};
use newpub_engine::core::{self as core, Command, Id, Length, ObjectKind, ObjectPatch, Rect, ShapeKind, ZOp};
use newpub_engine::{Action, Session, SessionAction};
use std::time::{Duration, Instant};

/// Zoom stops for Cmd+= / Cmd+- (25 ... 400 %).
const ZOOM_STOPS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0];
/// Edits of the same kind within this window are one undo step.
const COALESCE: Duration = Duration::from_millis(600);
/// Half-size of a selection handle's hit area, in screen points.
const HANDLE_HIT: f32 = 8.0;

/// Drawing tools on the toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    TextBox,
    Rectangle,
    Ellipse,
    Line,
    Freeform,
}

impl Tool {
    /// Tools that draw a new object by dragging out its corners (the Freeform tool places points instead).
    pub(crate) fn draws(self) -> bool {
        matches!(self, Tool::TextBox | Tool::Rectangle | Tool::Ellipse | Tool::Line)
    }

    pub const ALL: [(Tool, &'static str); 6] = [
        (Tool::Select, "Select"),
        (Tool::TextBox, "Text Box"),
        (Tool::Rectangle, "Rectangle"),
        (Tool::Ellipse, "Ellipse"),
        (Tool::Line, "Line"),
        (Tool::Freeform, "Freeform"),
    ];
}

/// In-app dialogs (egui windows, so they are reachable through AccessKit and in UI journeys).
#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    None,
    Picker(picker::PickerState),
    Print(print::PrintState),
    ExportPdf {
        path: String,
        crop_marks: bool,
        booklet: bool,
        /// Index into `sheets::choices`.
        sheet: usize,
    },
    Save {
        path: String,
    },
    Open {
        path: String,
    },
    /// Insert a picture: into the picture frame `into` (UI-35), or as a new frame on the page.
    InsertPicture {
        path: String,
        into: Option<Id>,
    },
    /// Save the publication into "My templates" (from the Save dialog).
    SaveTemplate {
        name: String,
        keep_text: bool,
        keep_images: bool,
    },
    /// Insert a text file into a text box (Insert > Text File).
    InsertText {
        path: String,
        target: Id,
    },
    /// The export dialog for every format (files.rs).
    Export(files::ExportState),
}

/// How far from its middle a line or a thin object can be clicked, screen points.
const THIN_HIT: f64 = 6.0;

pub const PRESETS: [(&str, &str, &str); 4] =
    [("Letter", "8.5in", "11in"), ("A4", "210mm", "297mm"), ("A5", "148mm", "210mm"), ("Custom", "", "")];

pub struct NewpubApp {
    pub session: Session,
    pub page: usize,
    pub tool: Tool,
    pub selection: Vec<Id>,
    /// Zoom: screen points per document point.
    pub zoom: f32,
    pub dialog: Dialog,
    /// The action waiting on the "Save changes?" prompt.
    unsaved: Option<guard::Pending>,
    /// The action to run once the Save dialog has saved the publication.
    after_save: Option<guard::Pending>,
    /// Close the window this frame (the publication was saved or discarded).
    close_window: bool,
    /// The user chose to close a publication with unsaved changes.
    close_confirmed: bool,
    /// How many times the window was let close (journeys observe it; the desktop app exits on the first).
    window_closes: u32,
    /// AutoRecover copies (the desktop app and recovery journeys).
    recovery: Option<recovery::Recovery>,
    /// Gallery item under the pointer last frame (name, the command it would apply): the canvas previews it.
    preview: Option<(String, Command)>,
    /// Set by galleries during this frame; becomes `preview` next frame.
    pub(crate) preview_next: Option<(String, Command)>,
    /// The page texture shown for the current preview: (texture, preview name, revision, page, scale key).
    preview_texture: Option<(TextureHandle, String, u64, usize, u32)>,
    /// Folder of the user's own templates ("My templates"); none means the feature is off.
    pub(crate) user_templates: Option<std::path::PathBuf>,
    /// Screen rect of the canvas, for drops.
    canvas_rect: egui::Rect,
    pub status: String,
    pub(crate) texture: Option<(TextureHandle, u64, usize, u32)>,
    /// Canvas page origin on screen (top-left of the page) from the last frame.
    page_origin: Pos2,
    drag_start: Option<Pos2>,
    drag_now: Option<Pos2>,
    /// Selected object being moved: total offset in document points.
    moving: Option<Vec2>,
    /// The zoom was set by "fit" and has not been changed since.
    pub fitted: bool,
    /// Size of the canvas viewport from the last frame (for "fit").
    canvas_size: Vec2,
    /// Resize handle being dragged: object, handle index (0 TL, 1 TR, 2 BL, 3 BR, 4 top, 5 bottom, 6 left,
    /// 7 right), original rect.
    resizing: Option<(Id, usize, Rect)>,
    /// The live resize or drawing drag keeps proportions (snap_ui.rs): Shift read every frame, against the
    /// default of what is dragged (a picture's corner keeps them without Shift).
    proportional: bool,
    /// The resized object's corner default, taken once when the drag began so a document change under the
    /// drag (an agent's, or an undo) cannot swap the rule between frames.
    resize_default: bool,
    /// A marquee drag with the Select tool over empty page: the selection kept under it (what Shift adds to;
    /// empty otherwise). The rectangle itself is `drag_start`..`drag_now`.
    marquee: Option<Vec<Id>>,
    /// What the live move or resize snapped to (snap_ui.rs).
    snap: snap_ui::SnapState,
    /// A drawing-tool drag: its press corner, snapped once when the drag began, and the lines it snapped to.
    drawing: Option<snap_ui::DrawStart>,
    /// A rotation-handle drag (rotate_ui.rs): the object, its rotation and the pointer's angle from its centre
    /// when the drag began; Shift, read every frame, constrains the angle to 15° steps.
    rotating: Option<rotate_ui::RotateStart>,
    /// The last coalescable edit: key, session revision right after it, time.
    run: Option<(String, u64, Instant)>,
    /// Accumulated nudge of the current run, in points.
    run_delta: (f64, f64),
    fields: Fields,
    recent: recent::Recent,
    /// Show the template picker before the first frame (UI-08; the desktop binary sets it).
    pub startup_picker: bool,
    /// When set, print jobs are written here as `job-<n>.pdf` instead of going to the OS print
    /// system (PR-07; journeys use it, since CI has no printer).
    pub print_spool: Option<std::path::PathBuf>,
    print_jobs: usize,
    last_print_job: Option<serde_json::Value>,
    /// Scroll, spread, units and keyboard-editing state (see view.rs).
    view: view::ViewState,
    /// Selection pane (see pane.rs).
    pane: pane::PaneState,
    /// Freeform tool and point editing (see freeform.rs).
    freeform: freeform::FreeformState,
    /// Active ribbon tab.
    ribbon_tab: shell::RibbonTab,
    /// Caret and text selection while editing a story (text_edit.rs).
    pub(crate) caret: Option<text_edit::Caret>,
    /// Rendered first pages of the built-in templates (start screen), by template id.
    template_previews: std::collections::HashMap<String, TextureHandle>,
    /// Page thumbnails: texture and the revision it shows, per page index.
    thumbs: std::collections::HashMap<usize, (TextureHandle, u64)>,
    /// Marker text put on the OS clipboard by the last object copy (None after a text copy).
    clip_objects: Option<String>,
    /// Fonts and styles installed into the egui context.
    themed: bool,
    pub(crate) insert_ui: tabs::insert::InsertState,
    pub(crate) styles_ui: styles_ui::StylesUi,
    pub(crate) design_ui: tabs::design::DesignState,
    pub(crate) mailings_ui: tabs::mailings::MailingsState,
    pub(crate) review_ui: tabs::review::ReviewState,
    pub(crate) checker_ui: checker::CheckerUi,
    /// A connected agent (`newpub --agent`).
    agent: Option<agent::Live>,
    pub(crate) agent_guard: agent::Guard,
    /// What an agent is doing in the window (hands.rs), and what came of it.
    job: Option<hands::Job>,
    job_result: Option<newpub_agent::ToolResult>,
    agent_ctx: Option<egui::Context>,
    /// Formatting chosen at a caret for the text typed there next (`format_state::format_text`).
    pub(crate) typing: Option<(text_edit::Caret, core::CharAttrs)>,
    /// Smart quotes and dashes while typing (Review > Smart Quotes).
    pub(crate) smart_typing: bool,
    /// Text last copied in this window with its formatting, used while the OS clipboard still holds that text.
    pub(crate) clip_text: Option<clipboard::RichText>,
    /// Reads the OS clipboard's HTML (set by the desktop program; journeys supply their own).
    pub clipboard_html: Option<Box<dyn FnMut() -> Option<String>>>,
    /// "Paste as Plain Text" was picked: the paste the system answers with keeps no formatting.
    pub(crate) paste_plain: bool,
    /// Folder file dialogs start in and bare file names go to. The desktop program starts with the last one used,
    /// or Documents; `None` (journeys, agent mode) is the session's folder.
    pub(crate) save_dir: Option<std::path::PathBuf>,
    /// The existing file the open dialog asks about replacing.
    pub(crate) replacing: Option<String>,
    /// A path chosen in the system's own save window, which has already asked about replacing it.
    pub(crate) replace_ok: Option<String>,
    /// The file last written by a dialog, with the status text that says so ("Show in Folder" goes with it).
    pub(crate) wrote: Option<(String, std::path::PathBuf)>,
}

/// Text buffers of the object and format panels.
#[derive(Default)]
pub(crate) struct Fields {
    owner: Option<Id>,
    size: String,
    x: String,
    y: String,
    w: String,
    h: String,
    columns: String,
    pub(crate) more: inspector::InspectorFields,
}

pub(crate) fn parse_len(s: &str) -> Option<Length> {
    core::units::parse_length(s).filter(|v| *v > 0.0).map(Length)
}

/// Files the OS asked to open while the app runs (macOS sends double-clicked documents as events, not arguments).
static OPEN_REQUESTS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());
static OPEN_CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

/// Queues `path` to open at the next frame. Callable from any thread.
pub fn request_open(path: std::path::PathBuf) {
    OPEN_REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).push(path);
    if let Some(ctx) = OPEN_CTX.get() {
        ctx.request_repaint();
    }
}

impl NewpubApp {
    pub fn new(session: Session) -> NewpubApp {
        NewpubApp {
            session,
            page: 0,
            tool: Tool::Select,
            selection: vec![],
            zoom: 0.9,
            dialog: Dialog::None,
            unsaved: None,
            after_save: None,
            close_window: false,
            close_confirmed: false,
            window_closes: 0,
            canvas_rect: egui::Rect::NOTHING,
            recovery: None,
            user_templates: None,
            preview: None,
            preview_next: None,
            preview_texture: None,
            status: String::new(),
            texture: None,
            page_origin: Pos2::ZERO,
            drag_start: None,
            drag_now: None,
            moving: None,
            fitted: false,
            canvas_size: Vec2::ZERO,
            resizing: None,
            proportional: false,
            resize_default: false,
            marquee: None,
            snap: snap_ui::SnapState::default(),
            drawing: None,
            rotating: None,
            run: None,
            run_delta: (0.0, 0.0),
            fields: Fields::default(),
            recent: recent::Recent::default(),
            startup_picker: false,
            print_spool: None,
            print_jobs: 0,
            last_print_job: None,
            view: view::ViewState::default(),
            pane: pane::PaneState::default(),
            freeform: freeform::FreeformState::default(),
            ribbon_tab: shell::RibbonTab::default(),
            caret: None,
            clip_objects: None,
            thumbs: Default::default(),
            template_previews: Default::default(),
            themed: false,
            insert_ui: Default::default(),
            agent: None,
            agent_guard: Default::default(),
            job: None,
            job_result: None,
            agent_ctx: None,
            typing: None,
            smart_typing: true,
            clip_text: None,
            clipboard_html: None,
            paste_plain: false,
            save_dir: None,
            replacing: None,
            replace_ok: None,
            wrote: None,
            styles_ui: Default::default(),
            design_ui: Default::default(),
            mailings_ui: Default::default(),
            review_ui: Default::default(),
            checker_ui: Default::default(),
        }
    }

    /// Keeps the recent-files list and the theme choice in the OS config dir (the desktop binary does this;
    /// journeys stay in memory).
    pub fn with_persistent_recent(mut self) -> NewpubApp {
        self.recent = recent::Recent::persistent();
        self.smart_typing = self.recent.setting("smart-typing").as_deref() != Some("off");
        // A publication opened before the app started (a file on the command line) counts as recent too.
        self.remember_recent();
        self
    }

    /// Opens a publication, or imports a Microsoft Publisher (.pub) file as a new one, closing the start screen.
    /// Failures go to the status bar. Returns whether it opened.
    pub fn open_file(&mut self, path: &std::path::Path) -> bool {
        let imported = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pub"));
        if self.act(SessionAction::Open { path: path.to_string_lossy().to_string() }).is_none() {
            return false;
        }
        if imported {
            // The import has no file of its own yet; the .pub goes on the recent list so it can be imported again.
            let abs = std::path::absolute(self.session.base_dir.join(path)).unwrap_or_else(|_| path.to_path_buf());
            self.recent.add(&abs);
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            self.status = format!("Imported from {name}");
        } else {
            self.remember_recent();
        }
        self.page = 0;
        self.selection.clear();
        self.end_text_edit();
        self.view.reset_transient();
        self.reset_gesture();
        self.thumbs.clear();
        if matches!(self.dialog, Dialog::Picker(_)) {
            self.dialog = Dialog::None;
        }
        true
    }
    /// File dialogs start in the folder last saved to, or Documents (the desktop program).
    pub fn with_save_folder(mut self) -> NewpubApp {
        let last = self.recent.setting("save-folder").map(std::path::PathBuf::from).filter(|d| d.is_dir());
        self.save_dir = last.or_else(dirs::document_dir).filter(|d| d.is_dir()).or_else(dirs::home_dir);
        self
    }

    /// Keeps the user's own templates ("My templates") in `dir`.
    pub fn with_user_templates(mut self, dir: std::path::PathBuf) -> NewpubApp {
        self.user_templates = Some(dir);
        self
    }

    /// Recent files, newest first.
    pub fn recent_files(&self) -> &[std::path::PathBuf] {
        self.recent.files()
    }

    fn remember_recent(&mut self) {
        if let Some(p) = self.session.path.clone() {
            self.recent.add(&p);
        }
    }

    /// Prepares an edit that replaces the previous one of the same `key` when it was made within 600 ms and
    /// nothing else changed the document since: undoes that edit. Returns whether it continues a run.
    fn begin_run(&mut self, key: &str) -> bool {
        let continues = matches!(&self.run, Some((k, rev, at))
            if k == key && *rev == self.session.revision() && at.elapsed() < COALESCE);
        if continues && self.session.can_undo() {
            self.act(SessionAction::Undo);
            true
        } else {
            self.run_delta = (0.0, 0.0);
            false
        }
    }

    fn end_run(&mut self, key: String, ok: bool) {
        self.run = ok.then(|| (key, self.session.revision(), Instant::now()));
    }

    /// Runs `cmd` as part of the coalescing run `key`.
    fn act_run(&mut self, key: String, cmd: Command) -> Option<newpub_engine::Outcome> {
        self.begin_run(&key);
        let out = self.act(cmd);
        self.end_run(key, out.is_some());
        out
    }

    fn nudge(&mut self, dx: f64, dy: f64) {
        let ids = self.selection.clone();
        if ids.is_empty() {
            return;
        }
        let dir = ((dx > 0.0) as i8 - (dx < 0.0) as i8, (dy > 0.0) as i8 - (dy < 0.0) as i8);
        let key = format!("nudge:{ids:?}:{dir:?}");
        let continued = self.begin_run(&key);
        if !continued {
            self.run_delta = (0.0, 0.0);
        }
        let total = (self.run_delta.0 + dx, self.run_delta.1 + dy);
        let out = self.act(Command::MoveObjects { ids, dx: Length(total.0), dy: Length(total.1) });
        if out.is_some() {
            self.run_delta = total;
        }
        self.end_run(key, out.is_some());
    }

    pub(crate) fn zoom_step(&mut self, dir: i32) {
        let z = self.zoom;
        let next = if dir > 0 {
            ZOOM_STOPS.iter().copied().find(|s| *s > z + 1e-4).unwrap_or(ZOOM_STOPS[ZOOM_STOPS.len() - 1])
        } else {
            ZOOM_STOPS.iter().copied().rev().find(|s| *s < z - 1e-4).unwrap_or(ZOOM_STOPS[0])
        };
        self.zoom = next;
        self.fitted = false;
        self.reset_scroll();
    }

    /// Zooms so the whole page fits the canvas.
    pub fn fit_page(&mut self) {
        let (w, h) = self.content_pts();
        let avail = if self.canvas_size.x > 80.0 && self.canvas_size.y > 80.0 {
            self.canvas_size - Vec2::splat(40.0)
        } else {
            Vec2::new(800.0, 700.0)
        };
        if w > 0.0 && h > 0.0 {
            self.zoom = (avail.x / w).min(avail.y / h).clamp(0.1, 8.0);
        }
        self.fitted = true;
        self.reset_scroll();
    }

    /// Runs an action and reports errors in the status bar.
    pub fn act(&mut self, a: impl Into<Action>) -> Option<newpub_engine::Outcome> {
        let before = self.session.revision();
        let a = a.into();
        // An agent at the controls keeps to the same rules as its tools, and its work is not the person's.
        let agent = self.agent_acts();
        if agent && let Err(e) = self.agent_may_run(&a) {
            self.status = format!("Error: {e}");
            return None;
        }
        match self.session.run(&a) {
            Ok(o) => {
                if !agent {
                    self.agent_guard.person_work =
                        self.session.dirty && (self.agent_guard.person_work || self.session.revision() != before);
                }
                self.sync_after_change();
                Some(o)
            }
            Err(e) => {
                self.status = format!("Error: {e}");
                None
            }
        }
    }

    /// Brings the view in step with the document after a change (an action here or from an agent): the current
    /// page and the selection must exist.
    pub(crate) fn sync_after_change(&mut self) {
        self.page = self.page.min(self.session.doc().pages.len().saturating_sub(1));
        self.selection.retain(|id| self.session.doc().objects.contains_key(id));
        // A deleted (or undone) source box ends "Link to Next Box".
        self.view.link_from = self.view.link_from.filter(|f| self.session.doc().objects.contains_key(f));
    }

    /// View state for UI journeys (`{q: view}`): zoom, whether the view is fitted, whether the zoom
    /// is one of the preset stops, selection, current page, tool.
    pub fn view_state(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "zoom": self.zoom,
            "fit": self.fitted,
            "zoom_stop": ZOOM_STOPS.iter().any(|z| (z - self.zoom).abs() < 1e-4),
            "selection": self.selection,
            "page": self.page,
            "tool": format!("{:?}", self.tool),
            "print_jobs": self.print_jobs,
            "last_print_job": self.last_print_job,
        });
        self.view_extra(&mut v);
        self.freeform_view(&mut v);
        v
    }

    /// Forgets a live canvas gesture (move, resize, rotation, marquee and its snap). Called where the document
    /// is replaced under the pointer, so a release cannot act on objects that no longer exist.
    pub(crate) fn reset_gesture(&mut self) {
        self.moving = None;
        self.resizing = None;
        self.proportional = false;
        self.resize_default = false;
        self.marquee = None;
        self.snap = snap_ui::SnapState::default();
        self.drawing = None;
        self.rotating = None;
        self.drag_start = None;
        self.drag_now = None;
    }

    /// Screen position of a document point on the current page (used by UI journeys).
    pub fn page_to_screen(&self, x: f64, y: f64) -> Pos2 {
        self.page_origin + Vec2::new(x as f32 * self.zoom, y as f32 * self.zoom)
    }

    pub(crate) fn screen_to_page(&self, p: Pos2) -> (f64, f64) {
        let d = (p - self.page_origin) / self.zoom;
        (d.x as f64, d.y as f64)
    }

    pub(crate) fn selected_text_frame(&self) -> Option<Id> {
        let d = self.session.doc();
        self.selection
            .iter()
            .copied()
            .find(|id| matches!(d.objects.get(id).map(|o| &o.kind), Some(ObjectKind::Text(_))))
    }

    /// Draws the whole UI into the root `ui`. Called by eframe and by the UI-journey harness.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !std::mem::replace(&mut self.themed, true) {
            ctx.plugin_or_default::<hands::Hands>();
            // Fonts registered now are usable from the next frame on.
            theme::install(&ctx);
            let dark = self.recent.dark_mode().unwrap_or(false);
            ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
            ctx.request_repaint();
            return;
        }
        if std::mem::take(&mut self.startup_picker) {
            // Work to recover comes first; the start screen follows if the user declines it.
            match self.recovery.as_mut().filter(|r| !r.offers.is_empty()) {
                Some(r) => r.picker_after = true,
                None => self.open_picker(),
            }
        }
        let _ = OPEN_CTX.set(ctx.clone());
        // A gallery hovered last frame previews on the canvas this frame.
        let next = self.preview_next.take();
        if next.as_ref().map(|p| &p.0) != self.preview.as_ref().map(|p| &p.0) {
            ctx.request_repaint();
        }
        self.preview = next;
        if self.preview.is_none() {
            self.preview_texture = None;
        }
        let requests = std::mem::take(&mut *OPEN_REQUESTS.lock().unwrap_or_else(|e| e.into_inner()));
        for path in requests {
            self.guard(guard::Pending::OpenFile(path));
        }
        self.window_events(&ctx);
        self.sync_units();
        self.agent_pump(&ctx);
        self.shortcuts(&ctx);
        let p = theme::palette(&ctx);
        let bar = |fill| egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, p.border));
        egui::Panel::top("header").exact_size(48.0).frame(egui::Frame::NONE).show(ui, |ui| self.header(ui));
        egui::Panel::top("ribbon")
            .frame(bar(p.surface).inner_margin(egui::Margin { left: 4, right: 4, top: 2, bottom: 4 }))
            .show(ui, |ui| self.ribbon(ui));
        egui::Panel::bottom("status").exact_size(30.0).frame(bar(p.surface)).show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("pages")
            .resizable(false)
            .exact_size(132.0)
            .frame(bar(p.surface).inner_margin(egui::Margin::symmetric(10, 10)))
            .show(ui, |ui| self.page_navigator(ui));
        egui::Panel::right("format")
            .resizable(false)
            .exact_size(272.0)
            .frame(bar(p.app_bg).inner_margin(egui::Margin::symmetric(10, 10)))
            .show(ui, |ui| self.format_panel(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.pasteboard)).show(ui, |ui| self.canvas(ui));
        self.dialogs(&ctx);
        self.unsaved_prompt(&ctx);
        self.recovery_prompt(&ctx);
        self.recovery_tick();
        self.tab_windows(&ctx);
        self.styles_window(&ctx);
        self.checker_windows(&ctx);
        self.selection_pane(&ctx);
    }

    pub(crate) fn open_picker(&mut self) {
        self.dialog = Dialog::Picker(picker::PickerState::new(self));
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::Key;
        self.validate_caret();
        let typing_in_widget = ctx.egui_wants_keyboard_input() && !self.canvas_focused(ctx);
        let events = ctx.input(|i| i.events.clone());
        let dialog_open = self.dialog != Dialog::None;
        // "Link to Next Box" is modal: Escape leaves it from anywhere (a dialog keeps its own Escape), and no
        // other key reaches the document until it ends.
        if self.view.link_from.is_some() {
            if !dialog_open
                && events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }))
            {
                self.cancel_link();
            }
            return;
        }
        // An open list or menu has the keyboard: nothing typed for it may reach the document.
        if typing_in_widget || egui::Popup::is_any_open(ctx) {
            return;
        }
        let editing = self.edit_target().filter(|f| self.caret_in(*f).is_some());
        for e in &events {
            match e {
                egui::Event::Copy => self.copy(ctx, false),
                egui::Event::Cut => self.copy(ctx, true),
                egui::Event::Paste(text) if !dialog_open => {
                    let plain = ctx.input(|i| i.modifiers.command && i.modifiers.shift);
                    self.paste(Some(text), plain || self.paste_plain);
                    self.paste_plain = false;
                }
                _ => {}
            }
            let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { continue };
            let (key, m) = (*key, *modifiers);
            if m.command {
                match key {
                    Key::Z if !m.shift => {
                        self.act(SessionAction::Undo);
                    }
                    Key::Y | Key::Z => {
                        self.act(SessionAction::Redo);
                    }
                    Key::P => self.dialog = Dialog::Print(print::PrintState::new(self)),
                    Key::E => self.open_export_pdf(),
                    Key::F => self.open_find(),
                    Key::S => self.open_save(),
                    Key::O => self.guard(guard::Pending::OpenDialog),
                    Key::N => self.guard(guard::Pending::New),
                    _ if dialog_open => {}
                    Key::A => self.select_all(),
                    Key::C => self.copy(ctx, false),
                    Key::X => self.copy(ctx, true),
                    Key::V => self.paste(None, m.shift),
                    Key::D => self.duplicate_selection(),
                    Key::G if m.shift => self.ungroup_selection(),
                    Key::G => self.group_selection(),
                    Key::B | Key::I | Key::U if editing.is_some() => self.toggle_char_style(key),
                    Key::CloseBracket => self.reorder(ZOp::Front),
                    Key::OpenBracket => self.reorder(ZOp::Back),
                    Key::Equals | Key::Plus => self.zoom_step(1),
                    Key::Minus => self.zoom_step(-1),
                    Key::Num0 => self.fit_page(),
                    Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End if editing.is_some() => {
                        self.caret_key(key, m);
                    }
                    _ => {}
                }
                continue;
            }
            if dialog_open {
                continue;
            }
            if let Some(frame) = editing {
                match key {
                    Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End => {
                        self.caret_key(key, m);
                        continue;
                    }
                    Key::Backspace => {
                        self.delete_at_caret(frame, false);
                        continue;
                    }
                    Key::Delete => {
                        self.delete_at_caret(frame, true);
                        continue;
                    }
                    Key::Escape => {
                        self.end_text_edit();
                        continue;
                    }
                    Key::Tab if self.current_cell().is_some() => {
                        self.tab_cell(!m.shift);
                        continue;
                    }
                    _ => {}
                }
            }
            let step = if m.shift { 10.0 } else { 1.0 };
            match key {
                Key::ArrowLeft => self.nudge(-step, 0.0),
                Key::ArrowRight => self.nudge(step, 0.0),
                Key::ArrowUp => self.nudge(0.0, -step),
                Key::ArrowDown => self.nudge(0.0, step),
                // A live move, resize or rotation is dropped first; the selection stays (Publisher's Escape).
                Key::Escape if self.cancel_gesture() => {}
                Key::Escape if self.freeform_escape() => {}
                Key::Escape => self.escape(),
                Key::Enter => self.freeform_enter(),
                Key::Tab => self.cycle_frame(!m.shift),
                Key::Delete => {
                    let ids = std::mem::take(&mut self.selection);
                    if !ids.is_empty() {
                        self.act(Command::DeleteObjects { ids });
                    }
                }
                Key::Backspace => self.backspace(),
                _ => {}
            }
        }
        // Typing into the selected text frame (at the caret; without one, at the end of the story).
        if dialog_open {
            return;
        }
        let Some(frame) = self.edit_target() else { return };
        for e in events {
            match e {
                egui::Event::Text(t) => self.key_text(frame, &t),
                egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } => {
                    let text = if modifiers.shift { "\u{2028}" } else { "\n" };
                    self.type_at_caret(frame, text);
                }
                _ => {}
            }
        }
    }

    /// Backspace: removes the last character of the selected text frame's story, or deletes the selection
    /// when it is not a text frame (or the frame is empty).
    fn backspace(&mut self) {
        if let Some(frame) = self.edit_target()
            && self.story_len(frame) > 0
        {
            self.delete_at_caret(frame, false);
            return;
        }
        let ids = std::mem::take(&mut self.selection);
        if !ids.is_empty() {
            self.act(Command::DeleteObjects { ids });
        }
    }

    fn story_len(&self, frame: Id) -> usize {
        let d = self.session.doc();
        self.story_id(frame).and_then(|s| d.story(s).ok()).map(|s| s.len()).unwrap_or(0)
    }

    pub(crate) fn reorder(&mut self, op: ZOp) {
        let ids = self.selection.clone();
        if ids.is_empty() {
            return;
        }
        self.act(SessionAction::BeginGroup);
        for id in ids {
            self.act(Command::SetZ { id, op });
        }
        self.act(SessionAction::EndGroup);
    }

    /// Tab / Shift+Tab: selects the next / previous frame of the selected text frame's story, wrapping around
    /// at either end.
    fn cycle_frame(&mut self, forward: bool) {
        if let Some(frame) = self.selected_text_frame() {
            self.go_to_box(frame, forward, true);
        }
    }

    /// Resolution for rendering the current page at this zoom, capped so the image fits in one GPU texture
    /// (beyond that the page is drawn scaled up).
    pub(crate) fn render_dpi(&self, ctx: &egui::Context, ppp: f32) -> f64 {
        let want = 72.0 * (self.zoom * ppp) as f64;
        let setup = &self.session.doc().setup;
        let longest = setup.width.0.max(setup.height.0);
        let max_side = ctx.input(|i| i.max_texture_side) as f64;
        if longest > 0.0 { want.min((max_side - 2.0) * 72.0 / longest) } else { want }
    }

    fn page_texture(&mut self, ctx: &egui::Context, ppp: f32) -> Option<TextureHandle> {
        let rev = self.session.revision();
        let scale_key = (self.zoom * ppp * 100.0) as u32;
        if let Some((name, cmd)) = self.preview.clone() {
            if let Some((t, n, r, p, s)) = &self.preview_texture
                && *n == name
                && *r == rev
                && *p == self.page
                && *s == scale_key
            {
                return Some(t.clone());
            }
            let dpi = self.render_dpi(ctx, ppp);
            if let Ok(pm) = self.session.render_page_preview(self.page, dpi, &cmd) {
                let img =
                    egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
                let tex = ctx.load_texture("page-preview", img, egui::TextureOptions::LINEAR);
                self.preview_texture = Some((tex.clone(), name, rev, self.page, scale_key));
                return Some(tex);
            }
        }
        if let Some((t, r, p, s)) = &self.texture
            && *r == rev
            && *p == self.page
            && *s == scale_key
        {
            return Some(t.clone());
        }
        let dpi = self.render_dpi(ctx, ppp);
        let pm = self.session.render_page(self.page, dpi).ok()?;
        let img = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
        let tex = ctx.load_texture("page", img, egui::TextureOptions::LINEAR);
        self.texture = Some((tex.clone(), rev, self.page, scale_key));
        Some(tex)
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        self.canvas_rect = full;
        self.canvas_view(ui);
        let area = ERect::from_min_max(full.max - self.canvas_size, full.max);
        self.flow_overlay(ui, area);
        self.freeform_overlay(ui, area);
    }

    /// Margin and grid guides, frame boundaries and empty-frame placeholders of the current page (the overflow badges are
    /// widgets in `flow_ui::badge_overlay`).
    fn draw_guides(&mut self, painter: &egui::Painter) {
        let doc = self.session.doc();
        let (t, b, l, r) = doc.page_margins(self.page);
        let (w, h) = (doc.setup.width.0, doc.setup.height.0);
        let a = self.page_to_screen(l, t);
        let z = self.page_to_screen(w - r, h - b);
        let guide = Color32::from_rgba_unmultiplied(200, 90, 170, 110);
        dashed_rect(painter, ERect::from_min_max(a, z), Stroke::new(1.0, guide), 4.0);
        let (xs, ys) = self.session.grid_lines(self.page);
        let grid = Stroke::new(1.0, Color32::from_rgba_unmultiplied(70, 130, 220, 130));
        for x in xs {
            let ends = [self.page_to_screen(x, t), self.page_to_screen(x, h - b)];
            painter.extend(egui::Shape::dashed_line(&ends, grid, 4.0, 4.0));
        }
        for y in ys {
            let ends = [self.page_to_screen(l, y), self.page_to_screen(w - r, y)];
            painter.extend(egui::Shape::dashed_line(&ends, grid, 4.0, 4.0));
        }
        let Some(page) = doc.pages.get(self.page) else { return };
        for id in &page.objects {
            let Some(o) = doc.objects.get(id) else { continue };
            if !matches!(o.kind, ObjectKind::Text(_)) {
                continue;
            }
            let rr = ERect::from_min_max(
                self.page_to_screen(o.rect.x, o.rect.y),
                self.page_to_screen(o.rect.right(), o.rect.bottom()),
            );
            if self.view.boundaries {
                dashed_rect(painter, rr, Stroke::new(1.0, Color32::from_gray(175)), 3.0);
            }
            let empty_story = doc.story_of(*id).ok().and_then(|sid| doc.story(sid).ok()).is_none_or(|st| st.is_empty());
            if empty_story && !self.selection.contains(id) {
                painter.text(
                    rr.center(),
                    egui::Align2::CENTER_CENTER,
                    "Text",
                    egui::FontId::proportional(12.0 * self.zoom.clamp(0.6, 1.6)),
                    Color32::from_gray(185),
                );
            }
        }
    }

    /// Outline of the object under the pointer (Select tool, not dragging).
    fn draw_hover(&self, painter: &egui::Painter, pointer: Option<Pos2>) {
        if self.tool != Tool::Select || self.drag_start.is_some() {
            return;
        }
        let Some(pos) = pointer else { return };
        let (x, y) = self.screen_to_page(pos);
        let Some(id) = self.hit(x, y).filter(|id| !self.selection.contains(id)) else { return };
        let Some(o) = self.session.doc().objects.get(&id) else { return };
        let c = theme::palette(painter.ctx()).primary;
        let deg = rotate_ui::drawn_rotation(o);
        self.frame_outline(painter, o.rect, deg, Stroke::new(1.0, c.gamma_multiply(0.6)));
    }

    /// The frame of `r` turned by `deg`: a closed polyline, since a rotated frame is no longer a screen rect.
    fn frame_outline(&self, painter: &egui::Painter, r: Rect, deg: f64, stroke: Stroke) {
        let pts = rotate_ui::rotated_corners(r, deg).map(|(x, y)| self.page_to_screen(x, y)).to_vec();
        painter.add(egui::Shape::closed_line(pts, stroke));
    }

    fn draw_selection(&self, painter: &egui::Painter) {
        let doc = self.session.doc();
        let accent = theme::palette(painter.ctx()).primary;
        for id in &self.selection {
            if let Some(o) = doc.objects.get(id) {
                // The live frame: the resize's rect or the object's, shifted by the live move, turned as shown.
                let (r, deg) = self.shown_frame(*id, o);
                let editing = self.caret.is_some_and(|c| c.frame == *id);
                let stroke = Stroke::new(
                    if editing { 1.0 } else { 1.5 },
                    accent.gamma_multiply(if editing { 0.5 } else { 1.0 }),
                );
                self.frame_outline(painter, r, deg, stroke);
                if o.locked || editing {
                    continue;
                }
                for c in self.screen_handles(r, deg) {
                    painter.circle_filled(c, 4.5, Color32::WHITE);
                    painter.circle_stroke(c, 4.5, Stroke::new(1.5, accent));
                }
                // The rotation handle is only grabbable at rest, so it is not drawn while the object is moved.
                if self.rotation_handle_target() == Some(*id) && self.moving.is_none() {
                    self.draw_rotation_handle(painter, r, deg);
                }
            }
        }
    }

    /// Topmost object shown on the current page under a document point.
    fn hit(&self, x: f64, y: f64) -> Option<Id> {
        let doc = self.session.doc();
        let page = doc.pages.get(self.page)?;
        // A line, or any object thinner than this, is caught a few screen pixels to either side of it.
        let slack = THIN_HIT / f64::from(self.zoom.max(0.01));
        page.objects.iter().rev().copied().find(|id| {
            // A rotated object is hit where it is drawn: the point is taken into the object's own frame.
            doc.objects.get(id).is_some_and(|o| {
                let (lx, ly) = rotate_ui::local_point(o, x, y);
                let (px, py) = ((slack - o.rect.w / 2.0).max(0.0), (slack - o.rect.h / 2.0).max(0.0));
                let r = Rect::new(o.rect.x - px, o.rect.y - py, o.rect.w + 2.0 * px, o.rect.h + 2.0 * py);
                self.is_shown(o) && r.contains(lx, ly)
            })
        })
    }

    /// Whether an object is drawn: neither hidden itself nor on a hidden layer.
    pub(crate) fn is_shown(&self, o: &core::Object) -> bool {
        !o.hidden && self.layer_of(o).is_none_or(|l| l.visible)
    }

    /// Whether an object may not be changed: its own lock or its layer's.
    pub(crate) fn is_locked(&self, o: &core::Object) -> bool {
        o.locked || self.layer_of(o).is_some_and(|l| l.locked)
    }

    fn layer_of(&self, o: &core::Object) -> Option<&core::Layer> {
        o.layer.and_then(|l| self.session.doc().layers.iter().find(|x| x.id == l))
    }

    /// Resize handle (0 TL, 1 TR, 2 BL, 3 BR, 4 top, 5 bottom, 6 left, 7 right) of a selected object under a
    /// screen position.
    fn handle_at(&self, p: Pos2) -> Option<(Id, usize, Rect)> {
        let doc = self.session.doc();
        for id in &self.selection {
            let Some(o) = doc.objects.get(id) else { continue };
            if o.locked || self.caret.is_some_and(|c| c.frame == *id) {
                continue;
            }
            let r = o.rect;
            for (i, c) in self.screen_handles(r, rotate_ui::drawn_rotation(o)).into_iter().enumerate() {
                if (c.x - p.x).abs() <= HANDLE_HIT && (c.y - p.y).abs() <= HANDLE_HIT {
                    return Some((*id, i, r));
                }
            }
        }
        None
    }

    /// A corner drag of this object keeps its proportions without Shift: a picture frame that holds a
    /// picture (Publisher's rule; a free corner drag would stretch or crop the photo). Shift flips the default.
    pub(crate) fn corner_default_proportional(&self, id: Id) -> bool {
        matches!(self.session.doc().objects.get(&id).map(|o| &o.kind), Some(ObjectKind::Image(img)) if img.asset.is_some())
    }

    /// The live drag keeps proportions (or a line's direction): a corner resize of a rect with a defined aspect,
    /// or a drawing drag, with `proportional` set. What the status bar and the `view` query report.
    pub(crate) fn constrained(&self) -> bool {
        self.proportional
            && (self.drawing.is_some() || self.resizing.is_some_and(|(_, h, r)| snap_ui::aspect_defined(r, h)))
    }

    /// The rect of the object being resized, for the current pointer position.
    fn resize_preview(&self) -> Option<(Id, Rect)> {
        let (id, handle, orig) = self.resizing?;
        let (a, b) = (self.drag_start?, self.drag_now?);
        let raw = (b - a) / self.zoom;
        if let Some(deg) = self.live_resize_rotation() {
            // A rotated object is resized in its own frame, with the anchor corner fixed on the page; nothing
            // snaps, since the page's targets are axis-aligned and its edges are not.
            return Some((id, rotate_ui::rotated_resize(orig, deg, handle, raw, self.proportional)));
        }
        if self.proportional && snap_ui::aspect_defined(orig, handle) {
            // The leading axis (already the only one `snap.delta` moves) is where the pointer or the snap target
            // is; the other side follows the original proportions from the fixed anchor corner.
            return Some((id, snap_ui::aspect_resize(orig, handle, raw, self.snap.delta)));
        }
        // The snap moves only the dragged edges, which are exactly the ones the pointer offset moves.
        Some((id, snap_ui::free_resize(orig, handle, raw + self.snap.delta)))
    }

    fn handle_canvas_input(&mut self, resp: &egui::Response) {
        // "Link to Next Box" is modal: the pointer only hovers and clicks the box the story continues in (or
        // cancels); presses and drags move, resize, edit and create nothing.
        if self.view.link_from.is_some() {
            resp.ctx.set_cursor_icon(egui::CursorIcon::Alias);
            if resp.clicked()
                && let Some(p) = resp.interact_pointer_pos()
            {
                let (x, y) = self.screen_to_page(p);
                self.finish_link(self.hit(x, y));
            }
            return;
        }
        // Over a guide (and no object), the pointer shows that the guide can be dragged.
        if self.tool == Tool::Select
            && let Some(p) = resp.hover_pos()
            && self.hit(self.screen_to_page(p).0, self.screen_to_page(p).1).is_none()
            && let Some(g) = self.guide_at(p)
        {
            resp.ctx.set_cursor_icon(match g.orientation {
                newpub_engine::core::Orientation::Horizontal => egui::CursorIcon::ResizeVertical,
                newpub_engine::core::Orientation::Vertical => egui::CursorIcon::ResizeHorizontal,
            });
        }
        if self.tool == Tool::Freeform {
            self.freeform_input(resp);
            return;
        }
        // Inside the text frame being edited, the mouse places the caret and selects text.
        let press = resp.ctx.input(|i| i.pointer.press_origin());
        if self.tool == Tool::Select
            && press.is_none_or(|p| self.handle_at(p).is_none() && self.rotation_handle_at(p).is_none())
            && self.text_pointer(resp, press)
        {
            return;
        }
        // Double-click on a text frame starts editing at the word under the pointer; on a shape, typing in it
        // (it gets a story the first time); on a table, in the cell under the pointer; on a picture frame, it
        // opens the Insert Picture dialog for that frame.
        if self.tool == Tool::Select
            && resp.double_clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (x, y) = self.screen_to_page(p);
            let kind = self.hit(x, y).and_then(|id| self.session.doc().objects.get(&id).map(|o| (id, o.kind.clone())));
            match kind {
                Some((id, ObjectKind::Text(_))) => {
                    let pos = self.hit_text(id, x, y);
                    self.select_word(id, pos);
                    return;
                }
                Some((id, ObjectKind::Shape(sh))) => {
                    if sh.story.is_none() && self.act(Command::AddShapeText { id }).is_none() {
                        return;
                    }
                    let pos = self.hit_text(id, x, y);
                    self.place_caret(id, pos, false);
                    return;
                }
                Some((id, ObjectKind::Table(_))) => {
                    if let Some((cell, _, _)) = self.cell_at(id, x, y) {
                        let pos = self.hit_text(cell, x, y);
                        self.select_word(cell, pos);
                    }
                    return;
                }
                // On a picture frame, choosing its picture (UI-35): the frame keeps its size and place.
                Some((id, ObjectKind::Image(_))) if self.takes_picture(id) => {
                    self.end_text_edit();
                    self.selection = vec![id];
                    self.open_picture_dialog(Some(id));
                    return;
                }
                _ => {}
            }
        }
        if resp.drag_started() {
            // egui reports a drag once the pointer has moved; the gesture began at the press origin. A gesture
            // that never saw its release (the document was replaced under it) must not shape this one.
            self.reset_gesture();
            self.drag_start = resp.ctx.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
            // Shift as held when the drag begins (egui keeps no modifiers for the press itself).
            let shift = resp.ctx.input(|i| i.modifiers.shift);
            // A drawing tool snaps the corner it started from once, now (Alt as held now places it freely);
            // the dragged corner follows below, every frame.
            if self.tool.draws()
                && let Some(p) = self.drag_start
            {
                let alt = resp.ctx.input(|i| i.modifiers.alt);
                self.drawing = Some(self.snap_draw_start(p, alt));
            }
            if self.tool == Tool::Select
                && let Some(p) = self.drag_start
            {
                // The rotation handle sits outside the frame, so it comes before the resize handles and the body.
                let rotating = self.start_rotation(p, shift);
                if rotating {
                    // `rotating` holds the gesture; the pointer's angle is read every frame below.
                } else if let Some(h) = self.handle_at(p) {
                    self.resizing = Some(h);
                    self.resize_default = self.corner_default_proportional(h.0);
                } else {
                    let (x, y) = self.screen_to_page(p);
                    match self.hit(x, y) {
                        Some(id) => {
                            if !self.selection.contains(&id) {
                                // Shift-drag on another object adds it and moves the whole selection.
                                if shift {
                                    self.end_text_edit();
                                    self.selection.push(id);
                                } else {
                                    self.selection = vec![id];
                                }
                            }
                            self.moving = Some(Vec2::ZERO);
                        }
                        // Objects come first; a guide is grabbed only where there is none.
                        None => match self.guide_at(p) {
                            Some(g) => {
                                self.view.guide_drag =
                                    Some(guides_ui::GuideDrag { id: Some(g.id), orientation: g.orientation });
                            }
                            // Empty page: a marquee. Shift keeps the current selection (still shown while the
                            // rectangle is dragged) and adds to it on release.
                            None => {
                                self.end_text_edit();
                                if !shift {
                                    self.selection.clear();
                                }
                                self.marquee = Some(self.selection.clone());
                            }
                        },
                    }
                }
            }
        }
        // Alt and Shift are read every frame, so pressing or releasing them in the middle of a drag takes effect
        // at once. Shift keeps proportions (or frees a picture's corner, whose default is to keep them); the
        // flag is settled before each snap, so the release uses the same rule as the last preview.
        let (alt, shift) = resp.ctx.input(|i| (i.modifiers.alt, i.modifiers.shift));
        self.proportional = match (self.resizing, &self.drawing) {
            (Some(_), _) => shift != self.resize_default,
            (None, Some(_)) => shift,
            _ => false,
        };
        // Shift while turning constrains the angle to 15° steps, read every frame too.
        if let Some(r) = self.rotating.as_mut() {
            r.steps = shift;
        }
        if self.tool == Tool::Select {
            if self.rotating.is_some() {
                resp.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if self.drag_start.is_none()
                && resp.hover_pos().is_some_and(|p| self.rotation_handle_at(p).is_some())
            {
                resp.ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        if resp.dragged() {
            self.drag_now = resp.interact_pointer_pos();
            if let (Some(m), Some(a), Some(b)) = (self.moving.as_mut(), self.drag_start, self.drag_now) {
                *m = (b - a) / self.zoom;
            }
            if self.moving.is_some() || self.resizing.is_some() || self.drawing.is_some() {
                self.update_snap(alt);
            }
        }
        if resp.drag_stopped() && self.view.guide_drag.is_some() {
            let area = self.view.canvas_area;
            self.drop_guide(resp.interact_pointer_pos().or(resp.ctx.pointer_latest_pos()), area);
            self.reset_gesture();
            return;
        }
        if resp.drag_stopped() {
            let b = self.drag_now.or(resp.interact_pointer_pos()).or(resp.ctx.pointer_latest_pos());
            let a = self.drag_start;
            self.drag_now = b;
            if let (Some(m), Some(a), Some(b)) = (self.moving.as_mut(), a, b) {
                *m = (b - a) / self.zoom;
            }
            if self.moving.is_some() || self.resizing.is_some() || self.drawing.is_some() {
                self.update_snap(alt);
            }
            if self.rotating.is_some() {
                self.finish_rotation();
            } else if let Some((id, r)) = self.resize_preview() {
                self.resizing = None;
                if let Some(o) = self.session.doc().objects.get(&id)
                    && o.rect != r
                {
                    self.act(Command::SetObject { id, patch: ObjectPatch { rect: Some(r), ..Default::default() } });
                }
            } else if let Some(m) = self.moving.take() {
                if m.length() > 0.5 && !self.selection.is_empty() {
                    let ids = self.selection.clone();
                    self.act(Command::MoveObjects { ids, dx: Length(m.x as f64), dy: Length(m.y as f64) });
                }
            } else if let Some(keep) = self.marquee.take() {
                // Escape ends the drag in egui too: that cancels the marquee rather than taking what is under it.
                if resp.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.selection = keep;
                } else if let (Some(a), Some(b)) = (a, b) {
                    self.select_marquee(&keep, a, b);
                }
            } else if let Some(corners) = self.drawing_corners() {
                // Escape ends a drawing drag too: it cancels the object rather than placing it (as in Publisher).
                if !resp.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.create_object(corners);
                }
            }
            self.reset_gesture();
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (x, y) = self.screen_to_page(p);
            if self.tool == Tool::Select {
                let hit = self.hit(x, y);
                // A click in an already selected text box, shape with text or table places the caret there.
                let editable = hit.filter(|id| self.selection == [*id]).and_then(|id| self.editable_at(id, x, y));
                let shift = resp.ctx.input(|i| i.modifiers.shift);
                match editable {
                    // Shift-click on another cell of the table being edited selects a block.
                    Some(ed) if shift && self.extend_cell_selection(ed) => {}
                    // Inside the one selected editable: the click places the caret; while editing, Shift
                    // extends the text selection instead.
                    Some(ed) if !shift || self.caret_in(ed).is_some() => {
                        let pos = self.hit_text(ed, x, y);
                        self.place_caret(ed, pos, shift);
                    }
                    // Shift-click adds an object to the selection or takes it out; on empty page it keeps it.
                    _ if shift => {
                        if let Some(id) = hit {
                            self.end_text_edit();
                            if self.selection.contains(&id) {
                                self.selection.retain(|s| *s != id);
                            } else {
                                self.selection.push(id);
                            }
                        }
                    }
                    _ => {
                        self.end_text_edit();
                        self.selection = hit.into_iter().collect();
                    }
                }
            } else {
                // A click without dragging creates a default-sized (2 × 1 in) object where the pointer is; nothing
                // is being lined up, so it does not snap.
                let (x0, y0) = (x, y);
                let (x1, y1) = self.screen_to_page(p + Vec2::new(144.0, 72.0) * self.zoom);
                self.create_object((x0, y0, x1, y1));
            }
        }
    }

    /// Starts "Link to Next Box": the next click on an empty text box continues `frame`'s story there.
    pub(crate) fn start_link(&mut self, frame: Id) {
        self.end_text_edit();
        self.view.link_from = Some(frame);
        self.status = "Click an empty text box to continue the story there (Esc cancels)".into();
    }

    /// A click while linking: an empty, unlinked text box continues the story; another text box keeps the
    /// mode with a hint; anything else cancels.
    fn finish_link(&mut self, target: Option<Id>) {
        let Some(from) = self.view.link_from else { return };
        let is_text =
            |id: &Id| self.session.doc().objects.get(id).is_some_and(|o| matches!(o.kind, ObjectKind::Text(_)));
        match target {
            Some(to) if to != from && self.is_link_target(to) => {
                self.view.link_from = None;
                if self.act(Command::LinkFrames { from, to }).is_some() {
                    self.status = "Text boxes linked".into();
                    self.selection = vec![to];
                }
            }
            Some(to) if to != from && is_text(&to) => {
                self.status =
                    "That text box already has text or is linked: click an empty text box, or press Esc to cancel"
                        .into();
            }
            _ => {
                self.view.link_from = None;
                self.status = "Linking cancelled: click an empty text box".into();
            }
        }
    }

    /// The end of a marquee drag: selects every object on the current page that lies entirely inside the
    /// rectangle `a`..`b` (screen points), plus the ids in `keep` (the selection held before a Shift-drag). As
    /// in Publisher, an object the rectangle only crosses is not taken, so a sweep over a few small objects does
    /// not catch the story box under them. Objects that are not shown (hidden, or on a hidden layer) are
    /// skipped, as the Selection Pane is the place to pick those; so are locked objects (their own lock or
    /// their layer's), which would make the engine refuse to move or align the whole selection.
    fn select_marquee(&mut self, keep: &[Id], a: Pos2, b: Pos2) {
        let (x0, y0) = self.screen_to_page(a);
        let (x1, y1) = self.screen_to_page(b);
        let m = Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
        let doc = self.session.doc();
        let Some(page) = doc.pages.get(self.page) else { return };
        let inside = |r: &Rect| r.x >= m.x && r.y >= m.y && r.right() <= m.right() && r.bottom() <= m.bottom();
        // What was selected keeps its order (its first object is the one the Format panel shows); what the sweep
        // adds follows in page order (back to front), the order Select All gives too.
        let taken = |id: &Id| {
            let free = |o: &core::Object| self.is_shown(o) && !self.is_locked(o) && inside(&o.rect);
            !keep.contains(id) && doc.objects.get(id).is_some_and(free)
        };
        let swept = page.objects.iter().copied().filter(taken);
        self.selection = keep.iter().copied().chain(swept).collect();
    }

    /// Creates the current tool's object between two corners in page points: `(x0, y0)` where the drag began and
    /// `(x1, y1)` where it ended, so a line keeps its direction. One undo step.
    fn create_object(&mut self, (x0, y0, x1, y1): (f64, f64, f64, f64)) {
        let rect = Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs().max(1.0), (y1 - y0).abs().max(1.0));
        let page = Some(self.page);
        let out = match self.tool {
            Tool::Select | Tool::Freeform => None,
            Tool::TextBox => self.act(Command::AddTextFrame { page, master: None, rect, columns: None, gutter: None }),
            Tool::Rectangle | Tool::Ellipse => {
                let kind = if self.tool == Tool::Rectangle { ShapeKind::Rect } else { ShapeKind::Ellipse };
                let stroke = Some(core::Stroke {
                    color: core::Color::BLACK,
                    width: Length(1.0),
                    dash: core::Dash::Solid,
                    cap: core::LineCap::Butt,
                    join: core::LineJoin::Miter,
                });
                self.act(Command::AddShape {
                    page,
                    master: None,
                    rect,
                    kind,
                    fill: Some(core::Color::rgb(255, 255, 255)),
                    stroke,
                })
            }
            Tool::Line => {
                let rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
                let stroke = Some(core::Stroke {
                    color: core::Color::BLACK,
                    width: Length(1.0),
                    dash: core::Dash::Solid,
                    cap: core::LineCap::Butt,
                    join: core::LineJoin::Miter,
                });
                let (rect, fh, fv) = normalize_line(rect);
                // A line drawn leftwards or upwards is stored flipped: the flip joins the add in one undo step.
                let flips = fh || fv;
                if flips {
                    self.act(SessionAction::BeginGroup);
                }
                let o =
                    self.act(Command::AddShape { page, master: None, rect, kind: ShapeKind::Line, fill: None, stroke });
                if flips {
                    if let Some(id) = o.as_ref().and_then(|o| o.created.first().copied()) {
                        self.act(Command::SetObject {
                            id,
                            patch: core::ObjectPatch { flip_h: Some(fh), flip_v: Some(fv), ..Default::default() },
                        });
                    }
                    self.act(SessionAction::EndGroup);
                }
                o
            }
        };
        if let Some(id) = out.and_then(|o| o.created.first().copied()) {
            self.selection = vec![id];
            if self.tool == Tool::TextBox {
                // A new text box is ready for typing.
                self.place_caret(id, 0, false);
            } else {
                self.end_text_edit();
            }
            self.tool = Tool::Select;
        }
    }
}

/// A dashed rectangle outline.
fn dashed_rect(painter: &egui::Painter, r: ERect, stroke: Stroke, dash: f32) {
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    for w in pts.windows(2) {
        painter.extend(egui::Shape::dashed_line(&[w[0], w[1]], stroke, dash, dash));
    }
}

/// A line's rect may have negative size; store a positive rect plus flips.
fn normalize_line(r: Rect) -> (Rect, bool, bool) {
    let fh = r.w < 0.0;
    let fv = r.h < 0.0;
    (Rect::new(r.x.min(r.x + r.w), r.y.min(r.y + r.h), r.w.abs(), r.h.abs()), fh, fv)
}

/// A number without trailing zeros.
pub(crate) fn fmt_num(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A length in points shown in inches.
pub(crate) fn fmt_len(pt: f64) -> String {
    format!("{}in", fmt_num(pt / 72.0))
}

pub(crate) fn labeled_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        let l = ui.label(label);
        ui.text_edit_singleline(value).labelled_by(l.id);
    });
}

impl eframe::App for NewpubApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        NewpubApp::ui(self, ui);
    }

    /// Runs while the window is hidden too, when `ui` does not: an agent's request does not wait until the person
    /// looks again.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let hidden = |v: &egui::ViewportInfo| v.minimized == Some(true) || v.occluded == Some(true);
        if self.themed && ctx.input(|i| hidden(i.viewport())) {
            self.agent_pump(ctx);
        }
    }
}
