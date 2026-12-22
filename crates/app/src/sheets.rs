//! Several copies of a page on one sheet of paper (half-sheet programs, cards, labels): the choices the Print and
//! Export dialogs offer, and drawing a whole sheet for printers that take pictures (Windows).

use newpub_engine::Imposition;
use newpub_engine::core::{Document, Length};
use newpub_io_pdf::impose::n_up_grid;

/// Papers a sheet can be, inches.
const PAPERS: [(&str, f64, f64); 5] = [
    ("Letter", 8.5, 11.0),
    ("Legal", 8.5, 14.0),
    ("Tabloid", 11.0, 17.0),
    ("A4", 210.0 / 25.4, 297.0 / 25.4),
    ("A3", 297.0 / 25.4, 420.0 / 25.4),
];

/// The "Copies per sheet" choices of a publication, each with the page layout it stands for. The first is one
/// page on paper of its own size; a publication made to be cut from a sheet has that sheet second.
pub(crate) fn choices(doc: &Document) -> Vec<(String, Imposition)> {
    let mut out = vec![("1 (paper the size of the page)".to_string(), Imposition::None)];
    if let Some(s) = &doc.sheet {
        out.push((format!("{} on this publication's sheet", s.columns * s.rows), Imposition::DocumentSheet));
    }
    let (w, h) = (doc.setup.width.0, doc.setup.height.0);
    for (name, a, b) in PAPERS {
        let (a, b) = (a * 72.0, b * 72.0);
        let count = |w1: f64, h1: f64| {
            let (c, r) = n_up_grid(w1, h1, w, h, 0.0);
            c * r
        };
        // The way round that holds more copies; upright when it makes no difference.
        let (n, side) = (count(a, b), count(b, a));
        let (n, sheet_width, sheet_height, turned) = if side > n { (side, b, a, " sideways") } else { (n, a, b, "") };
        if n >= 2 {
            let (sheet_width, sheet_height) = (Length(sheet_width), Length(sheet_height));
            let layout = Imposition::NUp { sheet_width, sheet_height, gap: Length(0.0), repeat: true };
            out.push((format!("{n} on {name}{turned}"), layout));
        }
    }
    out
}

/// The choice a dialog starts with: the publication's own sheet when it has one.
pub(crate) fn default_choice(doc: &Document) -> usize {
    usize::from(doc.sheet.is_some())
}

/// The layout of choice `i` (one page per sheet when the choice is gone).
pub(crate) fn layout(doc: &Document, i: usize) -> Imposition {
    choices(doc).into_iter().nth(i).map_or(Imposition::None, |c| c.1)
}

/// The "Copies per sheet" list. Hidden when only one copy fits any paper.
pub(crate) fn picker(ui: &mut egui::Ui, doc: &Document, choice: &mut usize) {
    let all = choices(doc);
    if all.len() < 2 {
        *choice = 0;
        return;
    }
    ui.horizontal(|ui| {
        ui.label("Copies per sheet");
        let shown = all.get(*choice).map(|c| c.0.clone()).unwrap_or_default();
        let combo =
            egui::ComboBox::from_id_salt("copies-per-sheet").width(220.0).selected_text(shown).show_ui(ui, |ui| {
                for (i, (name, _)) in all.iter().enumerate() {
                    ui.selectable_value(choice, i, name);
                }
            });
        combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Copies per sheet"));
    });
}

/// Draws one sheet at `dpi`: white paper with the pages in their places.
#[cfg(any(windows, test))]
pub(crate) fn render_sheet(
    session: &mut newpub_engine::Session,
    sheet: &newpub_io_pdf::impose::Sheet,
    dpi: f64,
) -> Result<newpub_engine::render::Pixmap, String> {
    use newpub_engine::render::Pixmap;
    let px = |pt: f64| (pt * dpi / 72.0).round();
    let mut out = Pixmap::new(px(sheet.width).max(1.0) as u32, px(sheet.height).max(1.0) as u32)
        .ok_or("the sheet is too large to print")?;
    out.data_mut().fill(255);
    let (w, h) = (out.width() as i64, out.height() as i64);
    // Copies of one page follow each other: it is drawn once.
    let mut last: Option<(usize, Pixmap)> = None;
    for slot in &sheet.slots {
        let Some(page) = slot.page else { continue };
        if last.as_ref().is_none_or(|(p, _)| *p != page) {
            last = Some((page, session.render_page(page, dpi).map_err(|e| e.to_string())?));
        }
        let Some((_, pm)) = &last else { continue };
        let (x0, y0) = (px(slot.x) as i64, px(slot.y) as i64);
        let (a, b) = (x0.clamp(0, w), (x0 + i64::from(pm.width())).clamp(0, w));
        for y in y0.max(0)..(y0 + i64::from(pm.height())).min(h) {
            let from = (((y - y0) * i64::from(pm.width()) + a - x0) * 4) as usize;
            let to = ((y * w + a) * 4) as usize;
            let n = ((b - a) * 4) as usize;
            // Premultiplied colour over white.
            for (d, s) in out.data_mut()[to..to + n].chunks_exact_mut(4).zip(pm.data()[from..from + n].chunks_exact(4))
            {
                for k in 0..3 {
                    d[k] = s[k].saturating_add(255 - s[3]);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use newpub_engine::{Session, SessionAction};

    fn half_sheet() -> Session {
        let mut s = Session::bundled();
        s.run(&SessionAction::NewFromPublicationType { id: "half-sheet".into() }.into()).unwrap();
        s
    }

    #[test]
    fn half_sheet_goes_twice_on_letter() {
        let s = half_sheet();
        let all = choices(s.doc());
        assert_eq!(all[default_choice(s.doc())], ("2 on this publication's sheet".into(), Imposition::DocumentSheet));
        assert!(all.iter().any(|c| c.0 == "2 on Letter sideways"));
        assert_eq!(choices(Session::bundled().doc()).iter().filter(|c| c.0.ends_with("Letter")).count(), 0);
    }

    #[test]
    fn a_drawn_sheet_holds_both_copies() {
        let mut s = half_sheet();
        let rect = newpub_engine::core::Rect::new(72.0, 72.0, 144.0, 144.0);
        let fill = Some(newpub_engine::core::Color::BLACK);
        let kind = newpub_engine::core::ShapeKind::Rect;
        s.run(
            &newpub_engine::core::Command::AddShape { page: Some(0), master: None, kind, rect, fill, stroke: None }
                .into(),
        )
        .unwrap();
        let (w, h) = (s.doc().setup.width.0, s.doc().setup.height.0);
        let plan = newpub_io_pdf::impose::plan(w, h, &[0], &Imposition::DocumentSheet, s.doc().sheet.as_ref()).unwrap();
        let pm = render_sheet(&mut s, &plan[0], 72.0).unwrap();
        assert_eq!((pm.width(), pm.height()), (792, 612));
        let dark = |x: u32, y: u32| pm.data()[((y * pm.width() + x) * 4) as usize] < 50;
        assert!(dark(144, 144) && dark(396 + 144, 144), "a copy on each half");
        assert!(!dark(300, 144) && !dark(700, 500), "white between and around them");
    }
}
