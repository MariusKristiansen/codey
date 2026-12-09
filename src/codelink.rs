//! Code links: `⟦codey:path[:line[-end]] "comment"⟧` in Claude's text. On a
//! line of its own the marker opens a gap with a snippet card (see gapview);
//! inside a sentence it is an underlined link. Either opens the files panel on
//! the lines, with the comment as a speech bubble.

use gtk::prelude::*;
use std::path::{Path, PathBuf};

const MAX_LINES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CodeRef {
    pub path: String,
    pub line: Option<u64>,
    pub end: Option<u64>,
    pub note: Option<String>,
}

impl CodeRef {
    /// The marker's body, after `⟦codey:`. Whitespace from wrapping is
    /// dropped from the path and collapsed in the comment.
    pub fn parse(body: &str) -> Option<CodeRef> {
        let body = body.trim();
        let (target, note) = match body.find('"') {
            Some(i) => (&body[..i], Some(body[i + 1..].trim_end().trim_end_matches('"'))),
            None => (body, None),
        };
        let target: String = target.chars().filter(|c| !c.is_whitespace()).collect();
        let (path, line, end) = split_range(&target);
        if path.is_empty() || path.starts_with('#') {
            return None;
        }
        let note = note.map(|n| n.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty());
        Some(CodeRef { path: path.to_string(), line, end, note })
    }

    pub fn resolve(&self, cwd: &str) -> PathBuf {
        let p = Path::new(&self.path);
        if p.is_absolute() {
            p.to_path_buf()
        } else if let Some(rest) = self.path.strip_prefix("~/") {
            PathBuf::from(crate::state::home_dir()).join(rest)
        } else {
            Path::new(cwd).join(p)
        }
    }

    fn range_label(&self) -> String {
        match (self.line, self.end) {
            (Some(a), Some(b)) if b > a => format!("{a}–{b}"),
            (Some(a), _) => a.to_string(),
            _ => String::new(),
        }
    }
}

/// `path`, `path:12` or `path:12-20`. A path that exists as written (a file
/// name with a colon) is taken whole.
pub fn split_range(arg: &str) -> (&str, Option<u64>, Option<u64>) {
    let Some((p, n)) = arg.rsplit_once(':') else { return (arg, None, None) };
    if p.is_empty() || Path::new(arg).exists() {
        return (arg, None, None);
    }
    let (a, b) = match n.split_once('-') {
        Some((a, b)) => (a.parse().ok(), b.parse().ok()),
        None => (n.parse().ok(), None),
    };
    match a {
        Some(a) => (p, Some(a), b.filter(|b| *b > a)),
        None => (arg, None, None),
    }
}

/// The card drawn under a code marker on its own line: the file and range,
/// the lines highlighted, and the comment as a bubble.
pub fn card(code: &CodeRef, cwd: &str) -> gtk::Widget {
    let path = code.resolve(cwd);
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("codey-code-card");

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.add_css_class("codey-code-head");
    let shown = path.strip_prefix(cwd).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| code.path.clone());
    let name = gtk::Label::builder().label(&shown).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::Start).build();
    name.add_css_class("codey-code-path");
    head.append(&name);
    let range = code.range_label();
    if !range.is_empty() {
        let r = gtk::Label::new(Some(&range));
        r.add_css_class("codey-code-range");
        head.append(&r);
    }
    card.append(&head);

    if let Some(line) = code.line {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let from = line as usize;
                let last = code.end.unwrap_or(line) as usize;
                let to = last.min(from + MAX_LINES - 1);
                let lines = crate::highlight::pango_lines(&path, &text, from, to);
                if !lines.is_empty() {
                    let width = to.to_string().len();
                    let numbers: Vec<String> = (from..from + lines.len()).map(|n| format!("{n:>width$}")).collect();
                    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    body.add_css_class("codey-code-body");
                    let ln = gtk::Label::builder().label(numbers.join("\n")).xalign(1.0).yalign(0.0).build();
                    ln.add_css_class("codey-code-ln");
                    let tx = gtk::Label::builder().use_markup(true).label(lines.join("\n")).xalign(0.0).yalign(0.0).build();
                    tx.add_css_class("codey-code-text");
                    body.append(&ln);
                    body.append(&tx);
                    card.append(&body);
                }
                if last > to {
                    let more = gtk::Label::builder().label(match last - to { 1 => "… 1 more line".to_string(), n => format!("… {n} more lines") }).xalign(0.0).build();
                    more.add_css_class("codey-code-more");
                    card.append(&more);
                }
            }
            Err(e) => {
                let err = gtk::Label::builder().label(e.to_string()).xalign(0.0).build();
                err.add_css_class("codey-code-more");
                card.append(&err);
            }
        }
    }

    if let Some(note) = &code.note {
        let tail = gtk::Label::new(Some("▲"));
        tail.add_css_class("codey-bubble-tail");
        tail.set_halign(gtk::Align::Start);
        let bubble = gtk::Label::builder().label(note).wrap(true).xalign(0.0).halign(gtk::Align::Start).build();
        bubble.add_css_class("codey-bubble");
        card.append(&tail);
        card.append(&bubble);
    }
    card.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_markers() {
        let c = CodeRef::parse(r#"src/files.rs:120-140 "picks the  root""#).unwrap();
        assert_eq!((c.path.as_str(), c.line, c.end, c.note.as_deref()), ("src/files.rs", Some(120), Some(140), Some("picks the root")));
        let c = CodeRef::parse("src/main.rs:7").unwrap();
        assert_eq!((c.line, c.end, c.note), (Some(7), None, None));
        let c = CodeRef::parse("README.md").unwrap();
        assert_eq!((c.path.as_str(), c.line), ("README.md", None));
        let c = CodeRef::parse("src/very/long/pa\n   th.rs:3 \"wrapped\n   comment\"").unwrap();
        assert_eq!((c.path.as_str(), c.note.as_deref()), ("src/very/long/path.rs", Some("wrapped comment")));
        assert!(CodeRef::parse("#12").is_none());
        assert!(CodeRef::parse("  ").is_none());
    }

    #[test]
    fn splits_ranges() {
        assert_eq!(split_range("a.rs:3-9"), ("a.rs", Some(3), Some(9)));
        assert_eq!(split_range("a.rs:9-3"), ("a.rs", Some(9), None));
        assert_eq!(split_range("a.rs:x"), ("a.rs:x", None, None));
        assert_eq!(split_range("a.rs"), ("a.rs", None, None));
    }
}
