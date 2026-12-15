//! Syntax highlighting for previews: syntect with bat's grammars (via
//! two-face), emitted as classed HTML so one page carries a light and a dark
//! theme and follows the system's.

use std::path::Path;
use std::sync::OnceLock;
use syntect::html::{ClassStyle, ClassedHTMLGenerator, css_for_theme_with_class_style};
use syntect::parsing::{BasicScopeStackOp, ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;
use two_face::theme::EmbeddedThemeName;

const STYLE: ClassStyle = ClassStyle::SpacedPrefixed { prefix: "hl-" };
const MAX_BYTES: usize = 1 << 20;
const MAX_LINE: usize = 4000;
const MAX_PATCH: usize = 2 << 20;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

thread_local! {
    /// The highlighting of codey's theme; none with the default theme.
    static THEMED: std::cell::RefCell<Option<std::rc::Rc<syntect::highlighting::Theme>>> = const { std::cell::RefCell::new(None) };
    /// What pages made after the theme was set add to their style.
    static PAGE_CSS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Code colours from a codey theme's palette.
fn from_palette(theme: &crate::theme::Theme) -> syntect::highlighting::Theme {
    use std::str::FromStr;
    use syntect::highlighting::{Color, FontStyle, ScopeSelectors, StyleModifier, ThemeItem, ThemeSettings};
    let colour = |c: &str| {
        let (r, g, b) = crate::theme::rgb(c);
        Color { r, g, b, a: 255 }
    };
    let (fg, bg) = (colour(&theme.foreground), colour(&theme.background));
    let half = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) / 2) as u8;
    let dim = Color { r: half(fg.r, bg.r), g: half(fg.g, bg.g), b: half(fg.b, bg.b), a: 255 };
    let p = |i: usize| colour(&theme.palette[i]);
    let item = |scopes: &str, c: Color, style: Option<FontStyle>| ThemeItem {
        scope: ScopeSelectors::from_str(scopes).unwrap_or_default(),
        style: StyleModifier { foreground: Some(c), background: None, font_style: style },
    };
    syntect::highlighting::Theme {
        name: Some(theme.name.clone()),
        author: None,
        settings: ThemeSettings { foreground: Some(fg), background: Some(bg), ..Default::default() },
        scopes: vec![
            item("comment, punctuation.definition.comment", dim, Some(FontStyle::ITALIC)),
            item("string", p(2), None),
            item("constant.numeric, constant.language, constant.character, constant.other, variable.other.constant", p(3), None),
            item("keyword, storage", p(5), None),
            item("entity.name.function, support.function, variable.function", p(4), None),
            item("entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, support.type, support.class, entity.other.inherited-class", p(6), None),
            item("entity.name.tag", p(1), None),
            item("entity.other.attribute-name", p(3), None),
            item("markup.heading, entity.name.section", p(4), Some(FontStyle::BOLD)),
            item("markup.inserted", p(2), None),
            item("markup.deleted", p(1), None),
        ],
    }
}

/// Makes code follow a codey theme, or the system's light or dark for `None`.
/// Returns the style that overrides the highlighting in pages already open.
pub fn set_theme(theme: Option<&crate::theme::Theme>) -> Option<String> {
    let made = theme.map(from_palette);
    // The pages carry the system-following highlighting; the reset keeps its
    // colours from showing through on the scopes the theme leaves alone.
    let css = made.as_ref().map(|t| {
        let rules = css_for_theme_with_class_style(t, STYLE).unwrap_or_default().replace(';', " !important;");
        format!("[class*=\"hl-\"] {{ color: inherit !important; background-color: transparent !important; font-style: normal !important; font-weight: inherit !important; }}\n{rules}")
    });
    PAGE_CSS.with(|c| *c.borrow_mut() = match (theme, &css) {
        (Some(t), Some(css)) => format!("{}{css}", t.page_vars(false)),
        _ => String::new(),
    });
    THEMED.with(|t| *t.borrow_mut() = made.map(std::rc::Rc::new));
    css
}

/// The theme's colours for a page codey makes itself, to go after its own style.
pub fn page_css() -> String {
    PAGE_CSS.with(|c| c.borrow().clone())
}

/// The theme CSS: dark by default, light under `prefers-color-scheme: light`.
pub fn css() -> String {
    let themes = two_face::theme::extra();
    let theme = |name| css_for_theme_with_class_style(themes.get(name), STYLE).unwrap_or_default();
    format!(
        "{}\n@media (prefers-color-scheme: light) {{\n{}\n}}",
        theme(EmbeddedThemeName::Nord),
        theme(EmbeddedThemeName::Github)
    )
}

fn alias(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "csproj" | "fsproj" | "vbproj" | "props" | "targets" | "xaml" | "axaml" | "resx" | "nuspec" | "config" | "plist" | "svg" => "xml",
        "jsonc" | "json5" | "webmanifest" | "har" => "json",
        "mjs" | "cjs" => "js",
        "mts" | "cts" => "ts",
        "env" => "sh",
        "service" | "timer" | "desktop" | "editorconfig" | "conf" => "ini",
        "wgsl" | "glsl" | "vert" | "frag" | "comp" => "c",
        _ => return None,
    })
}

fn find(path: &Path, first_line: &str) -> Option<&'static SyntaxReference> {
    let set = syntaxes();
    let name = path.file_name()?.to_str()?;
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    set.find_syntax_by_extension(name)
        .or_else(|| ext.as_deref().and_then(|e| set.find_syntax_by_extension(e)))
        .or_else(|| ext.as_deref().and_then(alias).and_then(|e| set.find_syntax_by_extension(e)))
        .or_else(|| match name {
            n if n.starts_with("Dockerfile") || n.starts_with("Containerfile") => set.find_syntax_by_name("Dockerfile"),
            n if n.starts_with(".env") => set.find_syntax_by_extension("sh"),
            "Makefile" | "GNUmakefile" => set.find_syntax_by_name("Makefile"),
            _ => None,
        })
        .or_else(|| set.find_syntax_by_first_line(first_line))
}

/// The language's name and the text as highlighted HTML, or None when the
/// file has no known grammar or is too big or too minified to be worth it.
pub fn highlight(path: &Path, text: &str) -> Option<(String, String)> {
    if text.len() > MAX_BYTES || text.lines().any(|l| l.len() > MAX_LINE) {
        return None;
    }
    let syntax = grammar(path, text.lines().next().unwrap_or_default())?;
    let mut html = ClassedHTMLGenerator::new_with_class_style(syntax, syntaxes(), STYLE);
    for line in LinesWithEndings::from(text) {
        html.parse_html_for_line_which_includes_newline(line).ok()?;
    }
    Some((syntax.name.clone(), html.finalize()))
}

/// A fenced code block in Markdown, by its info string's language (`rust`,
/// `cs`, `sh`, …), as classed HTML; None for an unknown language.
pub fn snippet(lang: &str, code: &str) -> Option<String> {
    let lang = lang.split([' ', ',', '{']).next()?.trim().to_ascii_lowercase();
    if lang.is_empty() || code.len() > MAX_BYTES {
        return None;
    }
    let set = syntaxes();
    let token = match lang.as_str() {
        "csharp" | "c#" => "cs",
        "shell" | "console" | "zsh" => "bash",
        "jsonc" | "json5" => "json",
        l => alias(l).unwrap_or(l),
    };
    let syntax = set.find_syntax_by_token(token).filter(|s| s.name != "Plain Text")?;
    let mut html = ClassedHTMLGenerator::new_with_class_style(syntax, set, STYLE);
    for line in LinesWithEndings::from(code) {
        html.parse_html_for_line_which_includes_newline(line).ok()?;
    }
    Some(html.finalize())
}

/// Lines `from..=to` (1-based) of `text` as Pango markup in the dark theme's
/// colours, for GTK labels. Plain escaped text when there is no grammar.
pub fn pango_lines(path: &Path, text: &str, from: usize, to: usize) -> Vec<String> {
    use syntect::easy::HighlightLines;
    let lines: Vec<&str> = LinesWithEndings::from(text).collect();
    let to = to.min(lines.len());
    let escape = |t: &str| gtk::glib::markup_escape_text(t.trim_end_matches(['\n', '\r'])).to_string();
    let plain = || lines[from.saturating_sub(1).min(to)..to].iter().map(|l| escape(l)).collect();
    if text.len() > MAX_BYTES || lines.iter().any(|l| l.len() > MAX_LINE) {
        return plain();
    }
    let Some(syntax) = grammar(path, lines.first().copied().unwrap_or_default()) else { return plain() };
    static NORD: OnceLock<syntect::highlighting::Theme> = OnceLock::new();
    let themed = THEMED.with(|t| t.borrow().clone());
    let theme = themed.as_deref().unwrap_or_else(|| NORD.get_or_init(|| two_face::theme::extra().get(EmbeddedThemeName::Nord).clone()));
    let mut h = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    for (i, line) in lines[..to].iter().enumerate() {
        let Ok(spans) = h.highlight_line(line, syntaxes()) else { return plain() };
        if i + 1 < from {
            continue;
        }
        out.push(
            spans
                .iter()
                .map(|(style, t)| {
                    let c = style.foreground;
                    format!("<span foreground=\"#{:02x}{:02x}{:02x}\">{}</span>", c.r, c.g, c.b, escape(t))
                })
                .collect(),
        );
    }
    out
}

fn grammar(path: &Path, first_line: &str) -> Option<&'static SyntaxReference> {
    find(path, first_line).filter(|s| s.name != "Plain Text")
}

/// One side of a diff: lines highlighted one at a time, each a self-contained
/// HTML fragment (the spans open at its start are reopened, and closed at its end).
struct Side {
    syntax: &'static SyntaxReference,
    state: ParseState,
    stack: ScopeStack,
}

fn open(html: &mut String, scope: Scope) {
    html.push_str("<span class=\"");
    for (i, atom) in scope.build_string().split('.').enumerate() {
        if i > 0 {
            html.push(' ');
        }
        html.push_str("hl-");
        html.push_str(atom);
    }
    html.push_str("\">");
}

fn escape(html: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            c => html.push(c),
        }
    }
}

impl Side {
    fn new(syntax: &'static SyntaxReference) -> Self {
        Side { syntax, state: ParseState::new(syntax), stack: ScopeStack::new() }
    }

    fn reset(&mut self) {
        *self = Side::new(self.syntax);
    }

    fn line(&mut self, text: &str) -> Option<String> {
        let line = format!("{text}\n");
        let ops = self.state.parse_line(&line, syntaxes()).ok()?;
        let mut html = String::new();
        for scope in self.stack.as_slice() {
            open(&mut html, *scope);
        }
        let mut cur = 0;
        for (i, op) in ops {
            let (a, b) = (cur.min(text.len()), i.min(text.len()));
            if b > a {
                escape(&mut html, &text[a..b]);
            }
            cur = i;
            self.stack
                .apply_with_hook(&op, |basic, _| match basic {
                    BasicScopeStackOp::Push(scope) => open(&mut html, scope),
                    BasicScopeStackOp::Pop => html.push_str("</span>"),
                })
                .ok()?;
        }
        escape(&mut html, &text[cur.min(text.len())..]);
        for _ in self.stack.as_slice() {
            html.push_str("</span>");
        }
        Some(html)
    }
}

/// Highlighted HTML for each line of a unified diff (`patch.split('\n')`),
/// None for headers and lines without a grammar. Removed lines are parsed as
/// the old file, added and context lines as the new one; every hunk starts
/// from a fresh state, since what precedes it is unknown.
pub fn patch(patch: &str) -> Vec<Option<String>> {
    if patch.len() > MAX_PATCH {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut path = String::new();
    let mut sides: Option<(Side, Side)> = None;
    let mut looked = false;
    let mut in_hunk = false;
    for line in patch.split('\n') {
        let mut html = None;
        if let Some(rest) = line.strip_prefix("diff --git ") {
            in_hunk = false;
            looked = false;
            sides = None;
            path = rest.rsplit(" b/").next().unwrap_or_default().trim_matches('"').to_string();
        } else if !in_hunk && line.starts_with("+++ ") {
            if &line[4..] != "/dev/null" {
                path = line[4..].trim_matches('"').trim_start_matches("b/").to_string();
            }
        } else if line.starts_with("@@") {
            in_hunk = true;
            if !looked {
                looked = true;
                sides = grammar(Path::new(&path), "").map(|s| (Side::new(s), Side::new(s)));
            }
            if let Some((old, new)) = &mut sides {
                old.reset();
                new.reset();
            }
        } else if in_hunk
            && line.len() <= MAX_LINE
            && let Some((old, new)) = &mut sides
        {
            match line.as_bytes().first() {
                Some(b' ') => {
                    old.line(&line[1..]);
                    html = new.line(&line[1..]);
                }
                Some(b'-') => html = old.line(&line[1..]),
                Some(b'+') => html = new.line(&line[1..]),
                _ => {}
            }
        }
        out.push(html);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fenced_snippets_by_language() {
        assert!(snippet("rust", "fn main() {}\n").is_some_and(|h| h.contains("hl-")));
        assert!(snippet("csharp", "var x = 1;\n").is_some());
        assert!(snippet("not-a-language", "x\n").is_none());
        assert!(snippet("", "x\n").is_none());
    }

    #[test]
    fn common_languages_are_found() {
        for (file, lang) in [
            ("a.rs", "Rust"),
            ("a.cs", "C#"),
            ("a.ts", "TypeScript"),
            ("a.tsx", "TypeScriptReact"),
            ("a.svelte", "Svelte"),
            ("Cargo.toml", "TOML"),
            ("a.csproj", "XML"),
            ("Dockerfile", "Dockerfile"),
            ("a.yaml", "YAML"),
            ("a.py", "Python"),
        ] {
            assert_eq!(find(Path::new(file), "").map(|s| s.name.as_str()), Some(lang), "{file}");
        }
        assert_eq!(find(Path::new("run"), "#!/usr/bin/env bash").map(|s| s.name.as_str()), Some("Bourne Again Shell (bash)"));
    }

    #[test]
    fn diff_lines_are_self_contained() {
        let p = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n let a = \"<b>\n-  x\";\n+  y\";\n";
        let hl = patch(p);
        assert_eq!(hl.len(), p.split('\n').count());
        assert!(hl[..4].iter().all(Option::is_none));
        for h in hl[4..7].iter() {
            let h = h.as_deref().unwrap();
            assert_eq!(h.matches("<span").count(), h.matches("</span>").count(), "{h}");
        }
        assert!(hl[4].as_deref().unwrap().contains("&lt;b&gt;"));
        assert!(hl[6].as_deref().unwrap().contains("hl-string"));
    }

    #[test]
    fn html_is_escaped() {
        let (_, html) = highlight(Path::new("a.rs"), "let s = \"<script>\";\n").unwrap();
        assert!(!html.contains("<script>") && html.contains("&lt;script&gt;"));
    }
}
