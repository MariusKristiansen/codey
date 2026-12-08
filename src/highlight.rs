//! Syntax highlighting for previews: syntect with bat's grammars (via
//! two-face), emitted as classed HTML so one page carries a light and a dark
//! theme and follows the system's.

use std::path::Path;
use std::sync::OnceLock;
use syntect::html::{ClassStyle, ClassedHTMLGenerator, css_for_theme_with_class_style};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;
use two_face::theme::EmbeddedThemeName;

const STYLE: ClassStyle = ClassStyle::SpacedPrefixed { prefix: "hl-" };
const MAX_BYTES: usize = 1 << 20;
const MAX_LINE: usize = 4000;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// The theme CSS: dark by default, light under `prefers-color-scheme: light`.
pub fn css() -> String {
    let themes = two_face::theme::extra();
    let theme = |name| css_for_theme_with_class_style(themes.get(name), STYLE).unwrap_or_default();
    format!(
        "{}\n@media (prefers-color-scheme: light) {{\n{}\n}}",
        theme(EmbeddedThemeName::OneHalfDark),
        theme(EmbeddedThemeName::OneHalfLight)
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
    let syntax = find(path, text.lines().next().unwrap_or_default())?;
    if syntax.name == "Plain Text" {
        return None;
    }
    let mut html = ClassedHTMLGenerator::new_with_class_style(syntax, syntaxes(), STYLE);
    for line in LinesWithEndings::from(text) {
        html.parse_html_for_line_which_includes_newline(line).ok()?;
    }
    Some((syntax.name.clone(), html.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn html_is_escaped() {
        let (_, html) = highlight(Path::new("a.rs"), "let s = \"<script>\";\n").unwrap();
        assert!(!html.contains("<script>") && html.contains("&lt;script&gt;"));
    }
}
