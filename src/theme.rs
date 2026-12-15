//! Themes: the terminal's colours, by name. A few are built in; your own are
//! JSON files in ~/.config/codey/themes/ (see "Themes" in the README), and
//! one with a built-in's name replaces it.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DEFAULT: &str = "codey";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Theme {
    pub name: String,
    pub foreground: String,
    pub background: String,
    /// The cursor's colour; the foreground when left out.
    pub cursor: Option<String>,
    /// The background of selected text; the terminal's own when left out.
    pub selection: Option<String>,
    /// The 16 ANSI colours: black, red, green, yellow, blue, magenta, cyan,
    /// white, then their bright versions.
    pub palette: Vec<String>,
    /// The colour of the line that marks things, such as the selected tab
    /// in the underline style; blue from the palette when left out.
    pub accent: Option<String>,
    pub tabs: Tabs,
}

/// How the tabs are drawn.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Tabs {
    /// "attached" (joined to the terminal), "pill" or "underline".
    pub style: String,
    /// Corner radius and height in pixels.
    pub radius: u32,
    pub height: u32,
}

pub const TAB_STYLES: [&str; 3] = ["attached", "pill", "underline"];

/// The colours a tab can be given, by name, with their place in the palette.
pub const TAB_COLOURS: [(&str, usize); 6] = [("red", 1), ("green", 2), ("yellow", 3), ("blue", 4), ("magenta", 5), ("cyan", 6)];

impl Default for Tabs {
    fn default() -> Self {
        Tabs { style: TAB_STYLES[0].into(), radius: 8, height: 34 }
    }
}

impl Default for Theme {
    fn default() -> Self {
        builtin(BUILTIN[0])
    }
}

/// name, foreground, background, cursor, selection, the 16 colours.
type Raw = (&'static str, &'static str, &'static str, &'static str, &'static str, [&'static str; 16]);

const BUILTIN: &[Raw] = &[
    ("codey", "#e6e6e6", "#282c34", "", "", [
        "#1d1f21", "#cc6666", "#b5bd68", "#f0c674", "#81a2be", "#b294bb", "#8abeb7", "#c5c8c6",
        "#666666", "#d54e53", "#b9ca4a", "#e7c547", "#7aa6da", "#c397d8", "#70c0b1", "#eaeaea",
    ]),
    ("Catppuccin Latte", "#4c4f69", "#eff1f5", "#dc8a78", "#acb0be", [
        "#5c5f77", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#acb0be",
        "#6c6f85", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#bcc0cc",
    ]),
    ("Catppuccin Mocha", "#cdd6f4", "#1e1e2e", "#f5e0dc", "#585b70", [
        "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
        "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
    ]),
    ("Dracula", "#f8f8f2", "#282a36", "", "#44475a", [
        "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2",
        "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff",
    ]),
    ("Gruvbox Dark", "#ebdbb2", "#282828", "", "#504945", [
        "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
        "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
    ]),
    ("Nord", "#d8dee9", "#2e3440", "", "#434c5e", [
        "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
        "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4",
    ]),
    ("Solarized Dark", "#839496", "#002b36", "", "#073642", [
        "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
        "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
    ]),
    ("Solarized Light", "#657b83", "#fdf6e3", "", "#eee8d5", [
        "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
        "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
    ]),
    ("Tokyo Night", "#c0caf5", "#1a1b26", "", "#283457", [
        "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
        "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5",
    ]),
];

fn builtin((name, foreground, background, cursor, selection, palette): Raw) -> Theme {
    let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
    Theme {
        name: name.into(),
        foreground: foreground.into(),
        background: background.into(),
        cursor: some(cursor),
        selection: some(selection),
        palette: palette.iter().map(|c| c.to_string()).collect(),
        accent: None,
        tabs: Tabs::default(),
    }
}

pub fn user_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("codey/themes")
}

fn is_colour(text: &str) -> bool {
    gtk::gdk::RGBA::parse(text).is_ok()
}

impl Theme {
    /// A theme file's text as a theme named after the file unless it names
    /// itself; whatever it leaves out or gets wrong comes from the default.
    fn parse(text: &str, file_name: &str) -> Result<Theme, String> {
        let mut theme: Theme = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let default = Theme::default();
        if !text.contains("\"name\"") || theme.name.trim().is_empty() {
            theme.name = file_name.to_string();
        }
        if !is_colour(&theme.foreground) {
            theme.foreground = default.foreground;
        }
        if !is_colour(&theme.background) {
            theme.background = default.background;
        }
        theme.cursor = theme.cursor.filter(|c| is_colour(c));
        theme.selection = theme.selection.filter(|c| is_colour(c));
        if theme.palette.len() != 16 || !theme.palette.iter().all(|c| is_colour(c)) {
            theme.palette = default.palette;
        }
        theme.accent = theme.accent.filter(|c| is_colour(c));
        if !TAB_STYLES.contains(&theme.tabs.style.as_str()) {
            theme.tabs.style = default.tabs.style;
        }
        theme.tabs.radius = theme.tabs.radius.min(20);
        theme.tabs.height = theme.tabs.height.clamp(24, 48);
        Ok(theme)
    }

    /// The built-in default, which leaves the panels and code to follow the
    /// system's light or dark instead of the theme.
    pub fn is_default(&self) -> bool {
        *self == Theme::default()
    }

    pub fn is_light(&self) -> bool {
        let (r, g, b) = rgb(&self.background);
        (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000 > 140
    }

    /// The colour variables of codey's own pages (stage, files, panel
    /// headers), as a user style sheet that overrides the pages' own.
    pub fn page_vars(&self, important: bool) -> String {
        let (b, f, p) = (&self.background, &self.foreground, &self.palette);
        let mix = |c: &str, pct: u32, with: &str| format!("color-mix(in srgb, {c} {pct}%, {with})");
        let scheme = if self.is_light() { "light" } else { "dark" };
        let vars = [
            ("bg", b.clone()),
            ("fg", f.clone()),
            ("chrome", mix(b, 93, "black")),
            ("dim", mix(f, 60, b)),
            ("line", mix(f, 16, b)),
            ("sel", mix(f, 12, b)),
            ("field", mix(f, 6, b)),
            ("card", mix(f, 5, b)),
            ("code", mix(f, 7, b)),
            ("accent", self.accent().to_string()),
            ("ok", p[2].clone()),
            ("add", p[2].clone()),
            ("good", p[2].clone()),
            ("del", p[1].clone()),
            ("bad", p[1].clone()),
            ("warn", p[3].clone()),
            ("blue", p[4].clone()),
            ("mod", p[4].clone()),
            ("purple", p[5].clone()),
            ("panel", mix(&p[4], 12, b)),
            ("panel-line", mix(&p[4], 35, b)),
            ("panel-dim", mix(&p[4], 50, f)),
            ("queue", mix(&p[3], 15, b)),
            ("overlay", mix(b, 95, "transparent")),
            ("media", if self.is_light() { mix(b, 93, "black") } else { "#000".into() }),
            ("add-bg", mix(&p[2], 13, "transparent")),
            ("del-bg", mix(&p[1], 13, "transparent")),
            ("hunk-bg", mix(&p[4], 12, "transparent")),
            ("hit", mix(self.accent(), 16, "transparent")),
            ("hb-bg", mix(f, 8, b)),
            ("hb-fg", f.clone()),
            ("hb-dim", mix(f, 60, b)),
            ("hb-line", mix(f, 16, b)),
            ("hb-hover", mix(f, 8, "transparent")),
            ("hb-active", mix(f, 15, "transparent")),
        ];
        let bang = if important { " !important" } else { "" };
        let mut css = String::from(":root {");
        for (name, value) in vars {
            css += &format!(" --{name}: {value}{bang};");
        }
        css + &format!(" color-scheme: {scheme}{bang}; }}\n")
    }

    pub fn accent(&self) -> &str {
        self.accent.as_deref().unwrap_or(&self.palette[4])
    }
}

/// Every theme, by name: the built-in ones, then yours added or in their place.
pub fn all() -> Vec<Theme> {
    let mut themes: Vec<Theme> = BUILTIN.iter().map(|raw| builtin(*raw)).collect();
    let mut files: Vec<PathBuf> = std::fs::read_dir(user_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    for path in files {
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| Theme::parse(&t, &stem));
        match parsed {
            Ok(theme) => match themes.iter_mut().find(|t| t.name == theme.name) {
                Some(slot) => *slot = theme,
                None => themes.push(theme),
            },
            Err(e) => eprintln!("codey: theme {}: {e}", path.display()),
        }
    }
    themes[1..].sort_by_key(|t| t.name.to_lowercase());
    themes
}

/// The theme with that name, or the default one.
pub fn find(name: &str) -> Theme {
    all().into_iter().find(|t| t.name == name).unwrap_or_default()
}

/// The red, green and blue of a colour; black for what isn't one.
pub fn rgb(colour: &str) -> (u8, u8, u8) {
    let part = |v: f32| (v * 255.0).round() as u8;
    gtk::gdk::RGBA::parse(colour).map_or((0, 0, 0), |c| (part(c.red()), part(c.green()), part(c.blue())))
}

/// A filled circle in that colour, the icon of a coloured tab.
pub fn dot(colour: &str) -> gtk::gdk::Texture {
    use gtk::prelude::*;
    const SIZE: usize = 32;
    let (r, g, b) = rgb(colour);
    let mut pixels = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let centre = (SIZE as f32 - 1.0) / 2.0;
            let distance = ((x as f32 - centre).powi(2) + (y as f32 - centre).powi(2)).sqrt();
            let alpha = (10.5 - distance).clamp(0.0, 1.0);
            pixels.extend([r, g, b, (alpha * 255.0) as u8]);
        }
    }
    let bytes = gtk::glib::Bytes::from_owned(pixels);
    gtk::gdk::MemoryTexture::new(SIZE as i32, SIZE as i32, gtk::gdk::MemoryFormat::R8g8b8a8, &bytes, SIZE * 4).upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_whole() {
        for raw in BUILTIN {
            let t = builtin(*raw);
            assert!(is_colour(&t.foreground) && is_colour(&t.background), "{}", t.name);
            assert!(t.palette.iter().all(|c| is_colour(c)), "{}", t.name);
            assert!(t.cursor.iter().chain(t.selection.iter()).all(|c| is_colour(c)), "{}", t.name);
        }
        assert_eq!(BUILTIN[0].0, DEFAULT);
    }

    #[test]
    fn a_file_fills_in_from_the_default() {
        let t = Theme::parse(r##"{"background": "#101010", "palette": ["#000"], "cursor": "nope"}"##, "mine").unwrap();
        assert_eq!(t.name, "mine");
        assert_eq!(t.background, "#101010");
        assert_eq!(t.foreground, Theme::default().foreground);
        assert_eq!(t.palette, Theme::default().palette);
        assert_eq!(t.cursor, None);
        assert_eq!(Theme::parse(r#"{"name": "Night"}"#, "file").unwrap().name, "Night");
        assert!(Theme::parse("not json", "x").is_err());
        let t = Theme::parse(r##"{"tabs": {"style": "round", "radius": 99, "height": 5}, "accent": "#ff8800"}"##, "t").unwrap();
        assert_eq!((t.tabs.style.as_str(), t.tabs.radius, t.tabs.height), ("attached", 20, 24));
        assert_eq!(t.accent(), "#ff8800");
        assert_eq!(Theme::default().accent(), Theme::default().palette[4]);
        assert!(Theme::default().is_default() && !t.is_default());
        assert!(find("Solarized Light").is_light() && !find("Nord").is_light());
        assert_eq!(rgb("#ff8000"), (255, 128, 0));
        assert!(t.page_vars(true).contains("--accent: #ff8800 !important;"));
    }
}
