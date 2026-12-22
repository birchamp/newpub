//! Reading the HTML a word processor or browser puts on the clipboard: the text with its bold, italic, underline,
//! strikethrough, superscript and subscript, and its paragraphs. Fonts, sizes and colours are left behind, so
//! pasted text takes the look of the text it lands in.

use newpub_engine::core::{Baseline, CharAttrs};

/// Elements that start and end a paragraph.
const BLOCKS: [&str; 18] = [
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "ul",
    "ol",
    "tr",
    "table",
    "blockquote",
    "pre",
    "section",
    "article",
    "dd",
];
/// Elements with no end tag.
const VOID: [&str; 9] = ["br", "img", "meta", "link", "hr", "input", "col", "wbr", "base"];
/// Elements whose contents are not text of the page.
const SILENT: [&str; 4] = ["head", "style", "script", "title"];

/// The formatted runs of an HTML fragment, paragraphs separated by `\n`. Empty when it holds no text.
pub(crate) fn runs_of(html: &str) -> Vec<(String, CharAttrs)> {
    let mut out = Out::default();
    let mut open: Vec<(String, CharAttrs, bool)> = vec![];
    let mut rest = html;
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            out.text(rest, &open);
            break;
        };
        out.text(&rest[..at], &open);
        rest = &rest[at..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |i| &r[i + 3..]);
            continue;
        }
        let Some(end) = tag_end(rest) else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let closing = tag.starts_with('/');
        let body = tag.trim_start_matches('/');
        let split = body.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(body.len());
        let (name, fields) = (body[..split].to_ascii_lowercase(), &body[split..]);
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue; // <!DOCTYPE>, <?xml?>
        }
        if BLOCKS.contains(&name.as_str()) {
            out.end_paragraph();
        }
        if closing {
            // Unclosed elements inside it end with it.
            if let Some(i) = open.iter().rposition(|(n, ..)| *n == name) {
                open.truncate(i);
            }
            continue;
        }
        if name == "br" {
            out.break_line(&open);
        }
        // Word writes a paragraph's empty namespace elements as <o:p></o:p>: they nest like any other.
        if VOID.contains(&name.as_str()) || tag.ends_with('/') {
            continue;
        }
        let (mut attrs, silent) = open.last().map(|(_, a, s)| (a.clone(), *s)).unwrap_or_default();
        style_of(&name, fields, &mut attrs);
        let silent = silent || SILENT.contains(&name.as_str());
        open.push((name, attrs, silent));
    }
    out.runs
}

/// Index of the `>` that ends the tag at the start of `s`, skipping quoted attribute values.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(i),
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
    }
    None
}

/// Adds what the element `name` and its `style` attribute say about character formatting. A style wins over the
/// element (Google Docs wraps everything in `<b style="font-weight:normal">`).
fn style_of(name: &str, fields: &str, a: &mut CharAttrs) {
    match name {
        "b" | "strong" => a.bold = Some(true),
        "i" | "em" | "cite" => a.italic = Some(true),
        "u" | "ins" => a.underline = Some(true),
        "s" | "strike" | "del" => a.strike = Some(true),
        "sup" => a.baseline = Some(Baseline::Superscript),
        "sub" => a.baseline = Some(Baseline::Subscript),
        _ => {}
    }
    for decl in attribute(fields, "style").unwrap_or_default().split(';') {
        let Some((key, value)) = decl.split_once(':') else { continue };
        let value = value.trim().to_ascii_lowercase();
        let on = |on: bool| on.then_some(true);
        match key.trim().to_ascii_lowercase().as_str() {
            "font-weight" => a.bold = on(value.starts_with("bold") || value.parse::<f64>().is_ok_and(|w| w >= 600.0)),
            "font-style" => a.italic = on(value.starts_with("italic") || value.starts_with("oblique")),
            "text-decoration" | "text-decoration-line" => {
                if value.contains("underline") {
                    a.underline = Some(true);
                }
                if value.contains("line-through") {
                    a.strike = Some(true);
                }
            }
            "vertical-align" if value == "super" => a.baseline = Some(Baseline::Superscript),
            "vertical-align" if value == "sub" => a.baseline = Some(Baseline::Subscript),
            _ => {}
        }
    }
}

/// The value of attribute `want` in the text after a tag's name.
fn attribute<'a>(mut s: &'a str, want: &str) -> Option<&'a str> {
    loop {
        s = s.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if s.is_empty() {
            return None;
        }
        let end = s.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(s.len());
        let key = &s[..end];
        s = s[end..].trim_start();
        let mut value = "";
        if let Some(r) = s.strip_prefix('=') {
            let r = r.trim_start();
            (value, s) = match r.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let r = &r[1..];
                    r.split_once(q).unwrap_or((r, ""))
                }
                _ => r.split_at(r.find(char::is_whitespace).unwrap_or(r.len())),
            };
        } else if key.is_empty() {
            return None;
        }
        if key.eq_ignore_ascii_case(want) {
            return Some(value);
        }
    }
}

#[derive(Default)]
struct Out {
    runs: Vec<(String, CharAttrs)>,
    /// A paragraph ended: its break is written when more text comes.
    ended: bool,
}

impl Out {
    fn push(&mut self, text: &str, attrs: &CharAttrs) {
        match self.runs.last_mut() {
            Some((t, a)) if a == attrs => t.push_str(text),
            _ => self.runs.push((text.to_string(), attrs.clone())),
        }
    }

    fn last_char(&self) -> Option<char> {
        self.runs.last().and_then(|(t, _)| t.chars().last())
    }

    fn trim_end(&mut self) {
        while self.last_char() == Some(' ')
            && let Some((t, _)) = self.runs.last_mut()
        {
            t.pop();
            if t.is_empty() {
                self.runs.pop();
            }
        }
    }

    fn end_paragraph(&mut self) {
        self.trim_end();
        // A line break at the end of a paragraph is that end.
        self.ended = self.last_char().is_some_and(|c| c != '\n');
    }

    fn break_line(&mut self, open: &[(String, CharAttrs, bool)]) {
        let attrs = open.last().map(|o| o.1.clone()).unwrap_or_default();
        self.trim_end();
        self.start_paragraph();
        self.push("\n", &attrs);
    }

    /// Writes the break of a paragraph that ended, in the formatting it ended with.
    fn start_paragraph(&mut self) {
        if std::mem::take(&mut self.ended)
            && let Some((t, _)) = self.runs.last_mut()
        {
            t.push('\n');
        }
    }

    fn text(&mut self, raw: &str, open: &[(String, CharAttrs, bool)]) {
        let (attrs, silent) = open.last().map(|(_, a, s)| (a.clone(), *s)).unwrap_or_default();
        if silent {
            return;
        }
        let mut text = String::new();
        // Runs of white space are one space, and none at the start of a paragraph. A no-break space is a
        // character of its own.
        let mut before = if self.ended { None } else { self.last_char() };
        for c in decode(raw).chars() {
            let c = if matches!(c, ' ' | '\t' | '\n' | '\r') { ' ' } else { c };
            if c == ' ' && before.is_none_or(|b| b == ' ' || b == '\n') {
                continue;
            }
            text.push(c);
            before = Some(c);
        }
        if !text.is_empty() {
            self.start_paragraph();
            self.push(&text, &attrs);
        }
    }
}

/// Text with its character references replaced.
fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let known = rest.find(';').filter(|end| *end <= 10).and_then(|end| entity(&rest[1..end]).map(|c| (c, end)));
        match known {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let code = match n.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => n.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "middot" => '·',
        "bull" => '•',
        "hellip" => '…',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "frac12" => '½',
        "frac14" => '¼',
        "dagger" => '†',
        "shy" => '\u{ad}',
        "eacute" => 'é',
        "egrave" => 'è',
        "ntilde" => 'ñ',
        "uuml" => 'ü',
        "ouml" => 'ö',
        "auml" => 'ä',
        "szlig" => 'ß',
        "ccedil" => 'ç',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs as `text` with `*` around bold, `/` around italic and `_` around underlined text.
    fn show(html: &str) -> String {
        runs_of(html)
            .into_iter()
            .map(|(t, a)| {
                let marks = [(a.bold, "*"), (a.italic, "/"), (a.underline, "_")];
                let m: String = marks.iter().filter(|(on, _)| *on == Some(true)).map(|(_, m)| *m).collect();
                format!("{m}{t}{}", m.chars().rev().collect::<String>())
            })
            .collect()
    }

    #[test]
    fn word_html() {
        let html = "<html><head><style>p {color: red}</style><title>x</title></head><body>\r\n<!--StartFragment-->\
            <p class=MsoNormal><b>Welcome</b> to the\r\n   <i>spring</i> fair<o:p></o:p></p>\r\n\r\n\
            <p class=MsoNormal><b><i><u>All</u></i></b> are welcome &amp; free&nbsp;entry</p><!--EndFragment--></body></html>";
        assert_eq!(show(html), "*Welcome* to the /spring/ fair\n*/_All_/* are welcome & free\u{a0}entry");
    }

    #[test]
    fn google_docs_html() {
        let html = r#"<meta charset='utf-8'><b style="font-weight:normal;" id="x"><p dir="ltr"><span style="font-size:11pt;font-weight:700;">Bold</span><span style="font-weight:400;font-style:italic"> slanted</span></p><br><p><span style="text-decoration:underline">Line</span></p></b>"#;
        assert_eq!(show(html), "*Bold*/ slanted\n/\n_Line_");
    }

    #[test]
    fn plain_and_broken() {
        assert_eq!(show("a < b"), "a ");
        assert_eq!(show("one<br/>two"), "one\ntwo");
        assert_eq!(show("R&D &#8212; &#x2019; &unknown;"), "R&D — ’ &unknown;");
        assert_eq!(show("<ul><li>one</li><li>two</li></ul>"), "one\ntwo");
        assert_eq!(show("<p></p><script>x()</script>"), "");
    }
}
