//! File dialogs: open, save, export, insert picture.

use crate::icons as ic;
use crate::{Dialog, NewpubApp, picker, print, theme, widgets};
use egui::{Align2, CornerRadius, Sense, Stroke, StrokeKind, Vec2, WidgetInfo, WidgetType};
use newpub_engine::action::ImageFormat;
use newpub_engine::{Imposition, PdfOptions, SessionAction};
use newpub_io_pdf::PdfStandard;
use std::path::{Path, PathBuf};

/// What a "Browse…" button asks the operating system for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Browse {
    /// Open a publication.
    OpenPub,
    /// Choose where to save a publication.
    SavePub,
    /// Open a picture.
    Picture,
    /// Open a text file to import.
    Text,
    /// Choose where to save a file (filter name, extension).
    Save(&'static str, &'static str),
    /// Choose a folder.
    Folder,
}

/// Show the native file dialog and return the chosen path (None when cancelled).
fn browse(kind: Browse, current: &str, folder: Option<&Path>) -> Option<String> {
    let mut dlg = rfd::FileDialog::new();
    let current = Path::new(current);
    if let Some(dir) = current.parent().filter(|d| !d.as_os_str().is_empty() && d.is_dir()).or(folder) {
        dlg = dlg.set_directory(dir);
    }
    let name = current.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let picked = match kind {
        Browse::OpenPub => dlg
            .add_filter("Publications", &["npub", "newspub", "pub"])
            .add_filter("Microsoft Publisher", &["pub"])
            .add_filter("All files", &["*"])
            .pick_file(),
        Browse::SavePub => dlg.add_filter("Publication", &["npub"]).set_file_name(name).save_file(),
        Browse::Picture => dlg
            .add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "bmp", "webp", "svg", "tif", "tiff"])
            .add_filter("All files", &["*"])
            .pick_file(),
        Browse::Text => {
            dlg.add_filter("Text files", &["txt", "text", "docx"]).add_filter("All files", &["*"]).pick_file()
        }
        Browse::Save(name, ext) => dlg.add_filter(name, &[ext]).set_file_name(name).save_file(),
        Browse::Folder => dlg.pick_folder(),
    };
    picked.map(|p| p.to_string_lossy().to_string())
}

/// A labelled path field with a Browse… button beside it, which opens in the folder of `value` or in `folder`.
/// True when a file was just chosen with the button.
fn path_field(ui: &mut egui::Ui, label: &str, value: &mut String, kind: Browse, folder: Option<&Path>) -> bool {
    let mut chosen = false;
    ui.horizontal(|ui| {
        let l = ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(240.0)).labelled_by(l.id);
        if widgets::small_button(ui, ic::FOLDER_OPEN, "Browse…", false, true).clicked()
            // The system's file dialog is the person's: an agent types the path.
            && !crate::hands::Hands::acting(ui.ctx())
            && let Some(p) = browse(kind, value, folder)
        {
            *value = p;
            chosen = true;
        }
    });
    chosen
}

/// `path` ending in one of `exts`: the first is added when it ends in none of them.
fn with_ext(path: &str, exts: &[&str]) -> String {
    let path = path.trim();
    let has = Path::new(path).extension().is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)));
    if has || path.is_empty() { path.to_string() } else { format!("{path}.{}", exts[0]) }
}

/// A file or folder already there: writing to it would replace something. An empty folder is free to use.
fn is_taken(path: &Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut dir) => dir.next().is_some(),
        Err(_) => path.exists(),
    }
}

/// `path`, or the first of "name 2.ext", "name 3.ext", … that is free.
fn free_path(path: &Path) -> PathBuf {
    if !is_taken(path) {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| path.with_file_name(format!("{stem} {n}{ext}"))).find(|p| !is_taken(p)).unwrap_or_default()
}

/// Opens the system's file manager at a file or folder.
fn show_in_folder(path: &Path) {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let cmd = Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt;
        // Explorer reads its command line itself: the quotes go around the path only.
        Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn()
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let cmd = Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    if let Err(e) = cmd {
        eprintln!("newpub: cannot open the folder: {e}");
    }
}

/// The export formats of the Export As dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Pdf,
    PdfX4,
    PdfUa,
    Booklet,
    Png,
    Jpeg,
    Html,
    Epub,
    Xps,
    PackAndGo,
}

impl ExportFormat {
    const ALL: [ExportFormat; 10] = [
        Self::Pdf,
        Self::PdfX4,
        Self::PdfUa,
        Self::Booklet,
        Self::Png,
        Self::Jpeg,
        Self::Html,
        Self::Epub,
        Self::Xps,
        Self::PackAndGo,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::PdfX4 => "PDF/X-4 for print shops",
            Self::PdfUa => "PDF/UA accessible PDF",
            Self::Booklet => "Booklet PDF",
            Self::Png => "PNG image",
            Self::Jpeg => "JPEG image",
            Self::Html => "Web page (HTML)",
            Self::Epub => "EPUB e-book",
            Self::Xps => "XPS document",
            Self::PackAndGo => "Pack and Go",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Pdf => "Fonts embedded, ready to share",
            Self::PdfX4 => "Press-ready, with crop marks and bleed",
            Self::PdfUa => "Tagged for screen readers",
            Self::Booklet => "Pages imposed for folding and stapling",
            Self::Png => "One page as a lossless picture",
            Self::Jpeg => "One page as a small picture",
            Self::Html => "A folder with a web page",
            Self::Epub => "Fixed-layout e-book",
            Self::Xps => "Fixed-layout XPS document",
            Self::PackAndGo => "Publication, fonts and pictures in one folder",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Pdf | Self::PdfX4 | Self::PdfUa => ic::FILE_PDF,
            Self::Booklet => ic::BOOK_OPEN,
            Self::Png => ic::FILE_PNG,
            Self::Jpeg => ic::FILE_JPG,
            Self::Html => ic::FILE_HTML,
            Self::Epub => ic::BOOK,
            Self::Xps => ic::FILE_DOC,
            Self::PackAndGo => ic::PACKAGE,
        }
    }

    /// What follows the publication's name in the suggested file name, and the endings the file may have (none
    /// for a folder; the first is the one suggested).
    fn file_name(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Pdf | Self::PdfX4 | Self::PdfUa => ("", &["pdf"]),
            Self::Booklet => (" booklet", &["pdf"]),
            Self::Png => (" page", &["png"]),
            Self::Jpeg => (" page", &["jpg", "jpeg"]),
            Self::Html => (" website", &[]),
            Self::Epub => ("", &["epub"]),
            Self::Xps => ("", &["xps", "oxps"]),
            Self::PackAndGo => (" packed", &[]),
        }
    }

    fn is_pdf(self) -> bool {
        matches!(self, Self::Pdf | Self::PdfX4 | Self::PdfUa | Self::Booklet)
    }

    fn is_folder(self) -> bool {
        matches!(self, Self::Html | Self::PackAndGo)
    }

    fn browse_kind(self) -> Browse {
        match self {
            Self::Html | Self::PackAndGo => Browse::Folder,
            Self::Png => Browse::Save("PNG image", "png"),
            Self::Jpeg => Browse::Save("JPEG image", "jpg"),
            Self::Epub => Browse::Save("EPUB e-book", "epub"),
            Self::Xps => Browse::Save("XPS document", "xps"),
            _ => Browse::Save("PDF", "pdf"),
        }
    }
}

/// State of the export dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportState {
    pub format: ExportFormat,
    pub path: String,
    /// Page range such as "1-3, 5"; empty means all pages.
    pub pages: String,
    pub crop_marks: bool,
    pub dpi: f64,
    pub quality: u8,
    pub include_pdf: bool,
    pub include_fonts: bool,
    /// "Copies per sheet" of a plain PDF: index into `sheets::choices`.
    pub(crate) sheet: usize,
}

impl ExportState {
    fn new(path: String, sheet: usize) -> Self {
        Self {
            format: ExportFormat::Pdf,
            path,
            sheet,
            pages: String::new(),
            crop_marks: false,
            dpi: 150.0,
            quality: 90,
            include_pdf: false,
            include_fonts: true,
        }
    }
}

/// Parse "1-3, 5" into 0-based page indices (None for empty or invalid input).
fn parse_pages(text: &str) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim().parse::<usize>().ok()?, b.trim().parse::<usize>().ok()?),
            None => {
                let n = part.parse::<usize>().ok()?;
                (n, n)
            }
        };
        if a == 0 || b < a || b > 100_000 {
            return None;
        }
        out.extend((a..=b).map(|n| n - 1));
    }
    (!out.is_empty()).then_some(out)
}

/// One selectable row of the format list: icon, name, one-line description.
fn format_row(ui: &mut egui::Ui, f: ExportFormat, selected: bool) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(250.0, 44.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, f.name()));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if selected {
            p.primary_soft
        } else if resp.hovered() {
            p.surface_alt
        } else {
            egui::Color32::TRANSPARENT
        };
        painter.rect_filled(rect, CornerRadius::same(8), fill);
        if selected {
            painter.rect_stroke(
                rect,
                CornerRadius::same(8),
                Stroke::new(1.0, p.primary.gamma_multiply(0.35)),
                StrokeKind::Inside,
            );
        }
        painter.text(
            rect.left_center() + Vec2::new(20.0, 0.0),
            Align2::CENTER_CENTER,
            f.icon(),
            theme::icon_font(20.0),
            p.primary,
        );
        let fg = if selected { p.primary } else { p.text };
        painter.text(rect.left_top() + Vec2::new(40.0, 14.0), Align2::LEFT_CENTER, f.name(), theme::medium(12.5), fg);
        painter.text(
            rect.left_top() + Vec2::new(40.0, 31.0),
            Align2::LEFT_CENTER,
            f.describe(),
            theme::medium(10.5),
            p.text_muted,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Save / Cancel button row shared by the simple dialogs; returns (confirmed, cancelled).
fn confirm_row(ui: &mut egui::Ui, confirm: &str) -> (bool, bool) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let ok = widgets::primary_button(ui, confirm).clicked();
        let cancel = widgets::secondary_button(ui, "Cancel").clicked();
        (ok, cancel)
    })
    .inner
}

impl NewpubApp {
    /// The path a dialog's file name stands for: bare names and relative paths go to the save folder.
    fn target_path(&self, typed: &str) -> String {
        match &self.save_dir {
            Some(dir) if !typed.trim().is_empty() => dir.join(typed.trim()).to_string_lossy().to_string(),
            _ => typed.trim().to_string(),
        }
    }

    /// Makes the folder of `path` the save folder and leaves only the file's name: a dialog shows the folder on a
    /// line of its own, where a long one does not push the name out of sight. Not without a save folder.
    pub(crate) fn go_to_folder(&mut self, path: &mut String) {
        let full = self.full_path(path);
        if self.save_dir.is_some()
            && let (Some(dir), Some(name)) = (full.parent(), full.file_name())
        {
            self.save_dir = Some(dir.to_path_buf());
            *path = name.to_string_lossy().to_string();
        }
    }

    /// Where a path of the session ends up on disk.
    fn full_path(&self, path: &str) -> PathBuf {
        let p = self.session.base_dir.join(path);
        std::path::absolute(&p).unwrap_or(p)
    }

    /// A file name for something made from this publication: its own name with `suffix` and `ext` ("" for a folder), next to it
    /// (or in the save folder). A publication that has no name yet never suggests a name that is taken.
    pub(crate) fn suggested_path(&mut self, suffix: &str, ext: &str) -> String {
        let title = self.session.doc().meta.title.trim().to_string();
        let named = self.session.path.is_some() || !title.is_empty();
        let name = if named { self.doc_title() } else { "publication".into() };
        // Characters no file name may have on some system.
        let name: String =
            name.chars().map(|c| if "/\\:*?\"<>|".contains(c) || c.is_control() { '-' } else { c }).collect();
        let file = if ext.is_empty() { format!("{name}{suffix}") } else { format!("{name}{suffix}.{ext}") };
        let own = self.session.path.as_deref().and_then(Path::parent).filter(|d| !d.as_os_str().is_empty());
        let mut path = own.or(self.save_dir.as_deref()).map_or_else(|| PathBuf::from(&file), |d| d.join(&file));
        if self.session.path.is_none() {
            let free = free_path(&self.full_path(&path.to_string_lossy()));
            path.set_file_name(free.file_name().unwrap_or_default());
        }
        let mut path = path.to_string_lossy().to_string();
        self.go_to_folder(&mut path);
        path
    }

    /// The buttons of a dialog that writes `typed` (which stands for the file `path`), under a line saying which
    /// folder it goes to. For a file that is already there, other than the publication's own when `saving`, the
    /// first press asks instead: Replace, or Keep Both under a free name. Returns (confirmed, cancelled).
    fn write_row(
        &mut self,
        ui: &mut egui::Ui,
        confirm: &str,
        typed: &mut String,
        path: &str,
        saving: bool,
    ) -> (bool, bool) {
        let full = self.full_path(path);
        if let Some(dir) = full.parent().filter(|_| !path.is_empty()) {
            widgets::hint(ui, &format!("In the folder {}", dir.display()));
        }
        if !path.is_empty() && self.replacing.as_deref() == Some(path) {
            let name = full.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let p = widgets::pal(ui);
            ui.add_space(6.0);
            let ask = format!("\u{201c}{name}\u{201d} is already in that folder. Replace it?");
            ui.label(egui::RichText::new(ask).color(p.danger));
            ui.add_space(4.0);
            return ui
                .horizontal(|ui| {
                    let ok = widgets::primary_button(ui, "Replace").clicked();
                    if widgets::secondary_button(ui, "Keep Both")
                        .on_hover_text("Save under a name that is not used yet")
                        .clicked()
                    {
                        *typed = Path::new(path)
                            .with_file_name(free_path(&full).file_name().unwrap_or_default())
                            .to_string_lossy()
                            .to_string();
                        self.replacing = None;
                    }
                    (ok, widgets::secondary_button(ui, "Cancel").clicked())
                })
                .inner;
        }
        let (mut ok, cancel) = confirm_row(ui, confirm);
        let same = |a: &Path, b: &Path| {
            a == b || a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b)
        };
        let own =
            saving && self.session.path.as_deref().is_some_and(|p| same(&self.full_path(&p.to_string_lossy()), &full));
        if ok && !own && self.replace_ok.as_deref() != Some(path) && is_taken(&full) {
            self.replacing = Some(path.to_string());
            ok = false;
        }
        (ok, cancel)
    }

    /// Says what was written where, and remembers its folder for the next file dialog.
    fn wrote(&mut self, verb: &str, path: &str) {
        let full = self.full_path(path);
        self.status =
            format!("{verb} {}", if self.save_dir.is_some() { full.display().to_string() } else { path.into() });
        if self.save_dir.is_some()
            && let Some(dir) = full.parent()
        {
            self.recent.set_setting("save-folder", &dir.to_string_lossy());
            self.save_dir = Some(dir.to_path_buf());
        }
        self.wrote = Some((self.status.clone(), full));
    }

    /// The status bar's "Show in Folder", while the status is about a file that was just written.
    pub(crate) fn show_in_folder_button(&mut self, ui: &mut egui::Ui) {
        if let Some((status, path)) = &self.wrote
            && *status == self.status
            && widgets::small_button(ui, ic::FOLDER_OPEN, "Show in Folder", false, true).clicked()
        {
            show_in_folder(path);
        }
    }

    pub(crate) fn open_export(&mut self) {
        let sheet = crate::sheets::default_choice(self.session.doc());
        let path = self.suggested_path("", "pdf");
        self.dialog = Dialog::Export(ExportState::new(path, sheet));
    }

    /// Run the export described by the dialog state; true on success.
    fn run_export(&mut self, st: &ExportState, path: String) -> bool {
        use ExportFormat as F;
        let file = path.clone();
        let action = match st.format {
            F::Pdf | F::PdfX4 | F::PdfUa | F::Booklet => {
                let print_ready = st.crop_marks || st.format == F::PdfX4;
                let options = PdfOptions {
                    crop_marks: print_ready,
                    bleed: print_ready,
                    imposition: match st.format {
                        F::Booklet => Imposition::Booklet,
                        F::Pdf => crate::sheets::layout(self.session.doc(), st.sheet),
                        _ => Imposition::None,
                    },
                    pages: parse_pages(&st.pages),
                    standard: match st.format {
                        F::PdfX4 => Some(PdfStandard::PdfX4),
                        F::PdfUa => Some(PdfStandard::PdfUa1),
                        _ => None,
                    },
                    separations: false,
                };
                SessionAction::ExportPdf { path, options }
            }
            F::Png | F::Jpeg => SessionAction::ExportImage {
                path,
                page: self.page,
                dpi: st.dpi,
                format: if st.format == F::Png { ImageFormat::Png } else { ImageFormat::Jpeg },
                quality: st.quality,
            },
            F::Html => SessionAction::ExportHtml { path },
            F::Epub => SessionAction::ExportEpub { path },
            F::Xps => SessionAction::ExportXps { path },
            F::PackAndGo => SessionAction::PackAndGo { dir: path, fonts: st.include_fonts, pdf: st.include_pdf },
        };
        if self.act(action).is_some() {
            self.wrote(&format!("Exported {} to", st.format.name()), &file);
            true
        } else {
            false
        }
    }

    fn export_dialog(&mut self, ctx: &egui::Context, st: &mut ExportState) -> bool {
        let mut close = false;
        dialog_window("Export As").show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(250.0);
                    for f in ExportFormat::ALL {
                        if format_row(ui, f, st.format == f).clicked() && st.format != f {
                            // A name the person typed stays; a suggested one follows the format.
                            let mut suggest = |f: ExportFormat| {
                                let (suffix, exts) = f.file_name();
                                self.suggested_path(suffix, exts.first().copied().unwrap_or(""))
                            };
                            if st.path == suggest(st.format) {
                                st.path = suggest(f);
                            }
                            st.format = f;
                        }
                    }
                });
                ui.vertical(|ui| {
                    ui.set_width(360.0);
                    let f = st.format;
                    widgets::section(ui, f.icon(), f.name(), |ui| {
                        widgets::hint(ui, f.describe());
                        ui.add_space(4.0);
                        if f.is_pdf() {
                            crate::labeled_field(ui, "Pages", &mut st.pages);
                            widgets::hint(ui, "For example 1-3, 5. Leave empty for all pages.");
                            if f == ExportFormat::PdfX4 {
                                widgets::hint(ui, "Crop marks and bleed are always included.");
                            } else {
                                ui.checkbox(&mut st.crop_marks, "Crop marks");
                            }
                            if f == ExportFormat::Pdf {
                                crate::sheets::picker(ui, self.session.doc(), &mut st.sheet);
                            }
                        }
                        if matches!(f, ExportFormat::Png | ExportFormat::Jpeg) {
                            widgets::hint(ui, "Exports the page you are viewing.");
                            ui.horizontal(|ui| {
                                ui.label("Resolution (dpi)");
                                ui.add(egui::DragValue::new(&mut st.dpi).range(36.0..=1200.0));
                            });
                            if f == ExportFormat::Jpeg {
                                ui.horizontal(|ui| {
                                    ui.label("Quality");
                                    ui.add(egui::Slider::new(&mut st.quality, 1..=100));
                                });
                            }
                        }
                        if f == ExportFormat::PackAndGo {
                            ui.checkbox(&mut st.include_fonts, "Include fonts");
                            ui.checkbox(&mut st.include_pdf, "Include PDF");
                        }
                    });
                    ui.add_space(6.0);
                    let chosen = path_field(ui, "Export file", &mut st.path, f.browse_kind(), self.save_dir.as_deref());
                    let exts = f.file_name().1;
                    let typed = if f.is_folder() { st.path.trim().to_string() } else { with_ext(&st.path, exts) };
                    let path = self.target_path(&typed);
                    // The system's save window asked about a file; a chosen folder was only pointed at.
                    if chosen && !f.is_folder() {
                        self.replace_ok = Some(path.clone());
                    }
                    if chosen {
                        self.go_to_folder(&mut st.path);
                    }
                    if f.is_folder() {
                        widgets::hint(ui, "A folder is created for this format.");
                    }
                    let (ok, cancel) = self.write_row(ui, "Export File", &mut st.path, &path, false);
                    if ok && self.run_export(st, path) {
                        close = true;
                    }
                    close |= cancel;
                });
            });
        });
        close
    }

    pub(crate) fn dialogs(&mut self, ctx: &egui::Context) {
        let mut dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        // Escape cancels any dialog.
        let mut close = !matches!(dialog, Dialog::None) && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if close && matches!(dialog, Dialog::Save { .. }) {
            self.save_finished(false);
        }
        match &mut dialog {
            Dialog::None => (self.replacing, self.replace_ok) = (None, None),
            Dialog::Picker(st) => close = picker::show(self, ctx, st),
            Dialog::Print(st) => close = print::show(self, ctx, st),
            Dialog::ExportPdf { path: typed, crop_marks, booklet, sheet } => {
                dialog_window("Export PDF").show(ctx, |ui| {
                    let chosen = widgets::section(ui, ic::FILE_PDF, "Where to save", |ui| {
                        path_field(ui, "PDF file", typed, Browse::Save("PDF", "pdf"), self.save_dir.as_deref())
                    });
                    let path = self.target_path(&with_ext(typed, &["pdf"]));
                    if chosen {
                        self.replace_ok = Some(path.clone());
                        self.go_to_folder(typed);
                    }
                    ui.add_space(6.0);
                    widgets::section(ui, ic::BOOK_OPEN, "Print options", |ui| {
                        ui.checkbox(crop_marks, "Crop marks");
                        ui.checkbox(booklet, "Booklet");
                        widgets::hint(ui, "Booklet places pages in folding order.");
                        if !*booklet {
                            crate::sheets::picker(ui, self.session.doc(), sheet);
                        }
                    });
                    let (ok, cancel) = self.write_row(ui, "Export", typed, &path, false);
                    if ok {
                        let options = PdfOptions {
                            crop_marks: *crop_marks,
                            bleed: *crop_marks,
                            imposition: if *booklet {
                                Imposition::Booklet
                            } else {
                                crate::sheets::layout(self.session.doc(), *sheet)
                            },
                            pages: None,
                            standard: None,
                            separations: false,
                        };
                        if self.act(SessionAction::ExportPdf { path: path.clone(), options }).is_some() {
                            self.wrote("Exported", &path);
                            close = true;
                        }
                    }
                    close |= cancel;
                });
            }
            Dialog::Save { path: typed } => {
                dialog_window("Save Publication").show(ctx, |ui| {
                    let chosen = widgets::section(ui, ic::FOLDER_OPEN, "Save as", |ui| {
                        let chosen = path_field(ui, "File name", typed, Browse::SavePub, self.save_dir.as_deref());
                        widgets::hint(ui, "Publications are saved as .npub files.");
                        chosen
                    });
                    let path = self.target_path(&with_ext(typed, &["npub", "newspub"]));
                    if chosen {
                        self.replace_ok = Some(path.clone());
                        self.go_to_folder(typed);
                    }
                    let mut as_template = false;
                    if self.user_templates.is_some() {
                        ui.add_space(4.0);
                        as_template = widgets::small_button(ui, ic::LAYOUT, "Save as Template", false, true)
                            .on_hover_text("Keep this publication in My templates, to start new ones from it")
                            .clicked();
                    }
                    let (ok, cancel) = self.write_row(ui, "Save File", typed, &path, true);
                    if as_template {
                        // The template dialog takes over from this one.
                        let title = self.session.doc().meta.title.clone();
                        self.dialog = Dialog::SaveTemplate { name: title, keep_text: true, keep_images: true };
                        close = true;
                    } else if ok && self.act(SessionAction::Save { path: path.clone() }).is_some() {
                        self.remember_recent();
                        self.wrote("Saved", &path);
                        close = true;
                        self.save_finished(true);
                    } else if cancel {
                        close = true;
                        self.save_finished(false);
                    }
                });
            }
            Dialog::Open { path } => {
                dialog_window("Open Publication").show(ctx, |ui| {
                    widgets::section(ui, ic::FOLDER_OPEN, "Open a file", |ui| {
                        path_field(ui, "File name", path, Browse::OpenPub, self.save_dir.as_deref());
                        widgets::hint(
                            ui,
                            "newpub publications (.npub), or Microsoft Publisher files (.pub) to import.",
                        );
                    });
                    let recent: Vec<_> = self.recent.files().to_vec();
                    if !recent.is_empty() {
                        ui.add_space(6.0);
                        widgets::section(ui, ic::BOOK, "Recent files", |ui| {
                            for file in recent {
                                let name =
                                    file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                if widgets::secondary_button(ui, &format!("Recent: {name}")).clicked()
                                    && self.open_file(&file)
                                {
                                    close = true;
                                }
                            }
                        });
                    }
                    let (ok, cancel) = confirm_row(ui, "Open File");
                    if ok && self.open_file(Path::new(&self.target_path(path))) {
                        close = true;
                    }
                    close |= cancel;
                });
            }
            Dialog::Export(st) => close = self.export_dialog(ctx, st),
            Dialog::InsertPicture { path, into } => {
                // The target frame may no longer take a picture (deleted, locked, hidden or on another page since
                // the dialog opened): then a new frame is placed, as the hint says.
                let into = into.filter(|id| self.takes_picture(*id));
                dialog_window("Insert Picture").show(ctx, |ui| {
                    widgets::section(ui, ic::IMAGE, "Picture", |ui| {
                        path_field(ui, "Picture file", path, Browse::Picture, self.save_dir.as_deref());
                        widgets::hint(ui, "PNG, JPEG, GIF, BMP, WebP or SVG.");
                        widgets::hint(
                            ui,
                            if into.is_some() {
                                "Goes into the selected picture frame, which keeps its size and place."
                            } else {
                                "Placed on the page as a new picture frame."
                            },
                        );
                    });
                    let (ok, cancel) = confirm_row(ui, "Place Picture");
                    if ok && self.place_picture(self.target_path(path), into, None) {
                        close = true;
                    }
                    close |= cancel;
                });
            }
            Dialog::SaveTemplate { name, keep_text, keep_images } => {
                dialog_window("Save as Template").show(ctx, |ui| {
                    widgets::section(ui, ic::LAYOUT, "Template", |ui| {
                        ui.horizontal(|ui| {
                            let l = ui.label("Template name");
                            ui.add(egui::TextEdit::singleline(name).desired_width(220.0)).labelled_by(l.id);
                        });
                        ui.checkbox(keep_text, "Keep text");
                        ui.checkbox(keep_images, "Keep pictures");
                        widgets::hint(ui, "Without them, text boxes and picture frames stay as empty placeholders.");
                    });
                    let (ok, cancel) = confirm_row(ui, "Save Template");
                    let clean = name.trim().replace(['/', '\\', ':'], "-");
                    if ok && clean.is_empty() {
                        self.status = "Give the template a name".into();
                    } else if ok && let Some(dir) = self.user_templates.clone() {
                        let file = dir.join(format!("{clean}.npubt"));
                        let a = SessionAction::SaveTemplate {
                            path: file.to_string_lossy().to_string(),
                            name: name.trim().to_string(),
                            keep_text: *keep_text,
                            keep_images: *keep_images,
                        };
                        if std::fs::create_dir_all(&dir).is_ok() && self.act(a).is_some() {
                            self.status = format!("Saved template {clean}");
                            self.template_previews.retain(|k, _| !k.starts_with("file:"));
                            close = true;
                        }
                    }
                    close |= cancel;
                });
            }
            Dialog::InsertText { path, target } => {
                let target = *target;
                dialog_window("Insert Text File").show(ctx, |ui| {
                    widgets::section(ui, ic::FILE_TEXT, "Text", |ui| {
                        path_field(ui, "Text file", path, Browse::Text, self.save_dir.as_deref());
                        widgets::hint(ui, "Plain text (.txt) or Word (.docx). The text goes in at the caret.");
                    });
                    let (ok, cancel) = confirm_row(ui, "Insert Text");
                    if ok {
                        let at = Some(self.insertion_point(target));
                        if self.act(SessionAction::ImportText { target, path: self.target_path(path), at }).is_some() {
                            close = true;
                        }
                    }
                    close |= cancel;
                });
            }
        }
        if !close && self.dialog == Dialog::None {
            self.dialog = dialog;
        }
    }
}

/// A dialog window centred near the top of the app window.
pub(crate) fn dialog_window(title: &str) -> egui::Window<'_> {
    egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_TOP, [0.0, 96.0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings() {
        assert_eq!(with_ext("program", &["npub", "newspub"]), "program.npub");
        assert_eq!(with_ext("St. Mark 12.24", &["pdf"]), "St. Mark 12.24.pdf");
        assert_eq!(with_ext("a.JPEG", &["jpg", "jpeg"]), "a.JPEG");
        assert_eq!(with_ext(" ", &["pdf"]), "");
    }

    #[test]
    fn free_names() {
        let dir = std::env::temp_dir().join(format!("newpub-free-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.pdf");
        assert_eq!(free_path(&file), file);
        std::fs::write(&file, "x").unwrap();
        std::fs::write(dir.join("a 2.pdf"), "x").unwrap();
        assert_eq!(free_path(&file), dir.join("a 3.pdf"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
