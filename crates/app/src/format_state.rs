//! What the Format panel's Text and Paragraph cards describe: the formatting of a range of text, where each
//! attribute is either the same everywhere or mixed. Publisher shows a blank box for a mixed value, and a button
//! that is not pressed; pressing it turns the attribute on for the whole range. The `view` query reports the same
//! summary as `text_format`, so journeys assert exactly what the panel shows.

use crate::NewpubApp;
use newpub_engine::core::{
    self as core, Align, Baseline, Caps, CharAttrs, Color, Command, Id, LineSpacing, ListStyle, ObjectKind,
    ResolvedChar, ResolvedPara, Story,
};
use std::ops::Range;

/// One value over a range of text: the same everywhere, or not.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Agg<T> {
    Uniform(T),
    Mixed,
}

impl<T: PartialEq> Agg<T> {
    fn of(mut items: impl Iterator<Item = T>) -> Option<Self> {
        let mut agg = Agg::Uniform(items.next()?);
        for v in items {
            agg.fold(v);
        }
        Some(agg)
    }

    fn fold(&mut self, v: T) {
        if let Agg::Uniform(u) = self
            && *u != v
        {
            *self = Agg::Mixed;
        }
    }

    /// The value when it is the same everywhere.
    pub(crate) fn get(&self) -> Option<&T> {
        match self {
            Agg::Uniform(v) => Some(v),
            Agg::Mixed => None,
        }
    }

    /// True when the value is `v` everywhere: "this button is pressed".
    pub(crate) fn is(&self, v: &T) -> bool {
        self.get() == Some(v)
    }

    pub(crate) fn is_mixed(&self) -> bool {
        matches!(self, Agg::Mixed)
    }
}

/// Character formatting over a range of a story.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextSummary {
    pub(crate) font: Agg<String>,
    pub(crate) size: Agg<f64>,
    pub(crate) bold: Agg<bool>,
    pub(crate) italic: Agg<bool>,
    pub(crate) underline: Agg<bool>,
    pub(crate) strike: Agg<bool>,
    pub(crate) color: Agg<Color>,
    pub(crate) baseline: Agg<Baseline>,
    pub(crate) caps: Agg<Caps>,
    /// Letter spacing in 1/1000 em.
    pub(crate) tracking: Agg<f64>,
}

impl TextSummary {
    /// The formatting of `start..end` (`None` meaning the start or the end of the story, as `FormatChars` reads
    /// them). An empty range describes what is typed at its position. Folds once per attribute span and paragraph
    /// style, never per char.
    pub(crate) fn of(doc: &core::Document, story: &Story, start: Option<usize>, end: Option<usize>) -> Self {
        let len = story.len();
        let a = start.unwrap_or(0).min(len);
        let b = end.unwrap_or(len).min(len);
        let mut pieces: Vec<ResolvedChar> = vec![];
        if a >= b {
            if let Some(para) = story.paras.get(story.para_index_at(a)) {
                pieces.push(doc.resolve_char(para, &story.typing_attrs_at(a)));
            }
        } else {
            let paras = para_spans(story);
            let mut pi = 0;
            for (r, run) in story.runs() {
                if r.end <= a {
                    continue;
                }
                if r.start >= b {
                    break;
                }
                let r = r.start.max(a)..r.end.min(b);
                while pi + 1 < paras.len() && paras[pi].end <= r.start {
                    pi += 1;
                }
                let mut last_style = None;
                for (j, span) in paras.iter().enumerate().skip(pi) {
                    if span.start >= r.end {
                        break;
                    }
                    let Some(para) = story.paras.get(j) else { break };
                    if last_style == Some(para.style) {
                        continue;
                    }
                    last_style = Some(para.style);
                    pieces.push(doc.resolve_char(para, run));
                }
            }
        }
        if pieces.is_empty() {
            pieces.push(ResolvedChar::from_attrs(&CharAttrs::default()));
        }
        Self::from_pieces(&pieces)
    }

    fn from_pieces(pieces: &[ResolvedChar]) -> Self {
        fn agg<T: PartialEq>(pieces: &[ResolvedChar], f: impl Fn(&ResolvedChar) -> T) -> Agg<T> {
            Agg::of(pieces.iter().map(f)).unwrap_or(Agg::Mixed)
        }
        TextSummary {
            font: agg(pieces, |c| c.font.clone()),
            size: agg(pieces, |c| c.size),
            bold: agg(pieces, |c| c.bold),
            italic: agg(pieces, |c| c.italic),
            underline: agg(pieces, |c| c.underline),
            strike: agg(pieces, |c| c.strike),
            color: agg(pieces, |c| c.color.clone()),
            baseline: agg(pieces, |c| c.baseline),
            caps: agg(pieces, |c| c.caps),
            tracking: agg(pieces, |c| c.tracking),
        }
    }

    /// True when any attribute the Text card shows differs across the range.
    pub(crate) fn any_mixed(&self) -> bool {
        self.font.is_mixed()
            || self.size.is_mixed()
            || self.bold.is_mixed()
            || self.italic.is_mixed()
            || self.underline.is_mixed()
            || self.strike.is_mixed()
            || self.color.is_mixed()
            || self.baseline.is_mixed()
            || self.caps.is_mixed()
            || self.tracking.is_mixed()
    }

    /// Whether `toggle`'s button is pressed: its value holds everywhere.
    pub(crate) fn is_on(&self, toggle: CharToggle) -> bool {
        match toggle {
            CharToggle::Bold => self.bold.is(&true),
            CharToggle::Italic => self.italic.is(&true),
            CharToggle::Underline => self.underline.is(&true),
            CharToggle::Strike => self.strike.is(&true),
            CharToggle::Superscript => self.baseline.is(&Baseline::Superscript),
            CharToggle::Subscript => self.baseline.is(&Baseline::Subscript),
            CharToggle::SmallCaps => self.caps.is(&Caps::SmallCaps),
            CharToggle::AllCaps => self.caps.is(&Caps::AllCaps),
        }
    }

    /// The patch a click on `toggle` applies: off when it is on everywhere, else on for the whole range.
    pub(crate) fn patch_for(&self, toggle: CharToggle) -> CharAttrs {
        let on = !self.is_on(toggle);
        let mut p = CharAttrs::default();
        match toggle {
            CharToggle::Bold => p.bold = Some(on),
            CharToggle::Italic => p.italic = Some(on),
            CharToggle::Underline => p.underline = Some(on),
            CharToggle::Strike => p.strike = Some(on),
            CharToggle::Superscript => p.baseline = Some(if on { Baseline::Superscript } else { Baseline::Normal }),
            CharToggle::Subscript => p.baseline = Some(if on { Baseline::Subscript } else { Baseline::Normal }),
            CharToggle::SmallCaps => p.caps = Some(if on { Caps::SmallCaps } else { Caps::Normal }),
            CharToggle::AllCaps => p.caps = Some(if on { Caps::AllCaps } else { Caps::Normal }),
        }
        p
    }
}

/// Each paragraph's chars including its separator, so a run that ends on the `\n` still meets that paragraph.
fn para_spans(story: &Story) -> Vec<Range<usize>> {
    let len = story.len();
    story.para_ranges().into_iter().map(|r| r.start..(r.end + 1).min(len).max(r.start + 1)).collect()
}

/// The two-state buttons of the Text card and the Cmd+B / I / U shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CharToggle {
    Bold,
    Italic,
    Underline,
    Strike,
    Superscript,
    Subscript,
    SmallCaps,
    AllCaps,
}

/// The kind of list a paragraph is in, without its bullet, format or indent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListKind {
    None,
    Bullet,
    Numbered,
}

impl ListKind {
    fn of(list: &ListStyle) -> Self {
        match list {
            ListStyle::None => ListKind::None,
            ListStyle::Bullet { .. } => ListKind::Bullet,
            ListStyle::Numbered { .. } => ListKind::Numbered,
        }
    }
}

/// Paragraph formatting over the paragraphs a range touches.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParaSummary {
    /// The paragraph style's name; `None` for no style.
    pub(crate) style: Agg<Option<String>>,
    pub(crate) align: Agg<Align>,
    pub(crate) list: Agg<ListKind>,
    pub(crate) line_spacing: Agg<LineSpacing>,
    pub(crate) space_before: Agg<f64>,
    pub(crate) space_after: Agg<f64>,
    pub(crate) indent_left: Agg<f64>,
    pub(crate) indent_first: Agg<f64>,
}

impl ParaSummary {
    /// The paragraphs `start..end` touches, as `FormatParas` reads them.
    pub(crate) fn of(doc: &core::Document, story: &Story, start: Option<usize>, end: Option<usize>) -> Self {
        let len = story.len();
        let a = story.para_index_at(start.unwrap_or(0).min(len));
        let b = story.para_index_at(end.unwrap_or(len).min(len)).max(a);
        let paras: Vec<&core::ParaAttrs> = story.paras.get(a..=b).map(|s| s.iter().collect()).unwrap_or_default();
        let resolved: Vec<ResolvedPara> = paras.iter().map(|p| doc.resolve_para(p)).collect();
        fn agg<T: PartialEq>(paras: &[ResolvedPara], f: impl Fn(&ResolvedPara) -> T) -> Agg<T> {
            Agg::of(paras.iter().map(f)).unwrap_or(Agg::Mixed)
        }
        let style =
            Agg::of(paras.iter().map(|p| p.style.and_then(|id| doc.styles.para.get(&id)).map(|s| s.name.clone())))
                .unwrap_or(Agg::Mixed);
        ParaSummary {
            style,
            align: agg(&resolved, |p| p.align),
            list: agg(&resolved, |p| ListKind::of(&p.list)),
            line_spacing: agg(&resolved, |p| p.line_spacing),
            space_before: agg(&resolved, |p| p.space_before),
            space_after: agg(&resolved, |p| p.space_after),
            indent_left: agg(&resolved, |p| p.indent_left),
            indent_first: agg(&resolved, |p| p.indent_first),
        }
    }

    /// True when any attribute the Paragraph card or the Style choice shows differs across the paragraphs.
    pub(crate) fn any_mixed(&self) -> bool {
        self.style.is_mixed()
            || self.align.is_mixed()
            || self.list.is_mixed()
            || self.line_spacing.is_mixed()
            || self.space_before.is_mixed()
            || self.space_after.is_mixed()
            || self.indent_left.is_mixed()
            || self.indent_first.is_mixed()
    }
}

impl NewpubApp {
    /// The editable the Text and Paragraph cards act on: the selected text box, the story of the selected shape,
    /// or the table cell being edited. `None` when the panel shows no text cards.
    pub(crate) fn text_cards_target(&self) -> Option<Id> {
        let first = *self.selection.first()?;
        let obj = self.session.doc().objects.get(&first)?;
        match &obj.kind {
            ObjectKind::Text(_) => Some(first),
            ObjectKind::Shape(sh) => sh.story,
            ObjectKind::Table(_) => self.caret.filter(|_| self.current_cell().is_some()).map(|c| c.frame),
            _ => None,
        }
    }

    /// The Text card's summary of `frame`'s target range, with that range.
    pub(crate) fn text_summary(&self, frame: Id) -> Option<(TextSummary, Option<usize>, Option<usize>)> {
        let doc = self.session.doc();
        let story = doc.story(self.story_id(frame)?).ok()?;
        let (start, end) = self.text_target_range(frame);
        if let Some(attrs) = self.pending_format()
            && let Some(para) = start.and_then(|at| story.paras.get(story.para_index_at(at)))
        {
            return Some((TextSummary::from_pieces(&[doc.resolve_char(para, attrs)]), start, end));
        }
        Some((TextSummary::of(doc, story, start, end), start, end))
    }

    /// The Paragraph card's summary of `frame`'s target paragraphs, with that range.
    pub(crate) fn para_summary(&self, frame: Id) -> Option<(ParaSummary, Option<usize>, Option<usize>)> {
        let doc = self.session.doc();
        let story = doc.story(self.story_id(frame)?).ok()?;
        let (start, end) = self.para_target_range(frame);
        Some((ParaSummary::of(doc, story, start, end), start, end))
    }

    /// A click on a Text card button or its shortcut: on for the whole range unless it is on everywhere, then off.
    /// `frame` may be a text box, a shape or a story; the command targets the story. One command, so one undo step.
    pub(crate) fn toggle_char(&mut self, frame: Id, toggle: CharToggle) {
        let Some((summary, ..)) = self.text_summary(frame) else { return };
        self.format_text(frame, summary.patch_for(toggle), None);
    }

    /// The formatting chosen at the caret for the next typed text, while the caret has not moved since.
    pub(crate) fn pending_format(&self) -> Option<&CharAttrs> {
        self.typing.as_ref().filter(|(c, _)| self.caret == Some(*c)).map(|(_, a)| a)
    }

    /// Applies `patch` to the selected text, or to the whole story when its box is selected but not edited. With
    /// a caret and nothing selected no text changes: the formatting is what is typed there next. `key` makes the
    /// edits of one field one undo step.
    pub(crate) fn format_text(&mut self, frame: Id, patch: CharAttrs, key: Option<String>) {
        let Some(target) = self.story_id(frame) else { return };
        if let Some(c) = self.caret_in(frame).filter(|c| !c.has_selection()) {
            let doc = self.session.doc();
            let here = || doc.story(target).map(|s| s.typing_attrs_at(c.pos)).unwrap_or_default();
            let mut attrs = self.pending_format().cloned().unwrap_or_else(here);
            attrs.overlay(&patch);
            self.typing = Some((c, attrs));
            return;
        }
        let (start, end) = self.text_target_range(frame);
        let cmd = Command::FormatChars { target, start, end, attrs: patch };
        match key {
            Some(key) => self.act_run(key, cmd),
            None => self.act(cmd),
        };
    }

    /// Clear Formatting: takes the character formatting off the text `format_text` would change.
    pub(crate) fn clear_text_format(&mut self, frame: Id) {
        if let Some(c) = self.caret_in(frame).filter(|c| !c.has_selection()) {
            self.typing = Some((c, CharAttrs::default()));
            return;
        }
        let (start, end) = self.text_target_range(frame);
        self.act(Command::ClearCharFormat { target: frame, start, end });
    }

    /// `text_format` of the `view` query: what the Text and Paragraph cards show, `null` for a mixed value (`style`
    /// is "None" for unstyled paragraphs, so `null` is mixed there too), or `null` altogether when the panel shows
    /// no text cards.
    pub(crate) fn format_view(&self) -> serde_json::Value {
        let Some(frame) = self.text_cards_target() else { return serde_json::Value::Null };
        let (Some((t, _, _)), Some((p, _, _))) = (self.text_summary(frame), self.para_summary(frame)) else {
            return serde_json::Value::Null;
        };
        let doc = self.session.doc();
        serde_json::json!({
            "font": t.font.get(),
            "size": t.size.get(),
            "color": t.color.get().map(|c| crate::inspector::hex_of(doc, c)),
            "bold": t.bold.get(),
            "italic": t.italic.get(),
            "underline": t.underline.get(),
            "strike": t.strike.get(),
            "superscript": t.baseline.get().map(|b| *b == Baseline::Superscript),
            "subscript": t.baseline.get().map(|b| *b == Baseline::Subscript),
            "small_caps": t.caps.get().map(|c| *c == Caps::SmallCaps),
            "all_caps": t.caps.get().map(|c| *c == Caps::AllCaps),
            "letter_spacing": t.tracking.get().map(|v| v / 10.0),
            "mixed_text": t.any_mixed(),
            "style": p.style.get().map(|name| name.clone().unwrap_or_else(|| "None".into())),
            "align": p.align.get(),
            "bullets": p.list.get().map(|l| *l == ListKind::Bullet),
            "numbered": p.list.get().map(|l| *l == ListKind::Numbered),
            "line_spacing": p.line_spacing.get(),
            "space_before": p.space_before.get(),
            "space_after": p.space_after.get(),
            "indent_left": p.indent_left.get(),
            "indent_first": p.indent_first.get(),
            "mixed_paragraphs": p.any_mixed(),
        })
    }
}
