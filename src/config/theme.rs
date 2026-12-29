use std::fmt;
use std::fs;
use std::path::Path;

use ratatui::style::Color;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, MapAccess, Visitor},
};

const THEME_BTOP_MIDNIGHT: &str = include_str!("../../config/themes/btop-midnight.toml");
const THEME_CATPPUCCIN_MOCHA: &str = include_str!("../../config/themes/catppuccin-mocha.toml");
const THEME_TOKYONIGHT: &str = include_str!("../../config/themes/tokyonight.toml");
const THEME_GRUVBOX_DARK: &str = include_str!("../../config/themes/gruvbox-dark.toml");
const THEME_NORD: &str = include_str!("../../config/themes/nord.toml");

/// Curated TrueColor themes bundled directly inside the Reflex binary.
pub const BUNDLED_THEME_NAMES: &[&str] = &[
    "btop-midnight",
    "catppuccin-mocha",
    "tokyonight",
    "gruvbox-dark",
    "nord",
];

/// Hex-encoded TrueColor RGB wrapper so themes serialize cleanly as `"#rrggbb"` to/from
/// `theme.toml` while converting cheaply to `ratatui::style::Color`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn to_color(self) -> Color {
        Color::Rgb(self.r, self.g, self.b)
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Parses `#rrggbb`, `rrggbb`, `#rgb`, or `rgb` hex color strings.
    pub fn from_hex(raw: &str) -> Result<Self, String> {
        let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16)
                    .map_err(|_| format!("invalid hex color: {raw}"))?;
                let g = u8::from_str_radix(&s[2..4], 16)
                    .map_err(|_| format!("invalid hex color: {raw}"))?;
                let b = u8::from_str_radix(&s[4..6], 16)
                    .map_err(|_| format!("invalid hex color: {raw}"))?;
                Ok(Self::new(r, g, b))
            }
            3 => {
                let r = u8::from_str_radix(&s[0..1], 16)
                    .map_err(|_| format!("invalid hex color: {raw}"))?;
                let g = u8::from_str_radix(&s[1..2], 16)
                    .map_err(|_| format!("invalid hex color: {raw}"))?;
                let b = u8::from_str_radix(&s[2..3], 16)
                    .map_err(|_| format!("invalid hex color: {raw}"))?;
                Ok(Self::new(r * 17, g * 17, b * 17))
            }
            _ => Err(format!("expected #rrggbb or #rgb hex color, got: {raw}")),
        }
    }
}

impl From<RgbColor> for Color {
    fn from(value: RgbColor) -> Self {
        value.to_color()
    }
}

impl Serialize for RgbColor {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for RgbColor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct RgbVisitor;

        impl<'de> Visitor<'de> for RgbVisitor {
            type Value = RgbColor;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a hex color string like \"#89b4fa\" or a table { r, g, b }")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                RgbColor::from_hex(v).map_err(de::Error::custom)
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut r: Option<u8> = None;
                let mut g: Option<u8> = None;
                let mut b: Option<u8> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "r" => r = Some(map.next_value()?),
                        "g" => g = Some(map.next_value()?),
                        "b" => b = Some(map.next_value()?),
                        other => {
                            return Err(de::Error::unknown_field(other, &["r", "g", "b"]));
                        }
                    }
                }
                Ok(RgbColor::new(
                    r.ok_or_else(|| de::Error::missing_field("r"))?,
                    g.ok_or_else(|| de::Error::missing_field("g"))?,
                    b.ok_or_else(|| de::Error::missing_field("b"))?,
                ))
            }
        }

        deserializer.deserialize_any(RgbVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BorderPalette {
    pub active: RgbColor,
    pub inactive: RgbColor,
    pub modal: RgbColor,
    pub chrome: RgbColor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfacePalette {
    pub background: RgbColor,
    pub foreground: RgbColor,
    pub muted: RgbColor,
    pub gutter_fg: RgbColor,
    pub cursor_line: RgbColor,
    pub selection_bg: RgbColor,
    pub filler_fg: RgbColor,
    pub filler_char: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPalette {
    pub added_line_bg: RgbColor,
    pub added_inline_bg: RgbColor,
    pub removed_line_bg: RgbColor,
    pub removed_inline_bg: RgbColor,
    pub changed_line_bg: RgbColor,
    pub changed_inline_bg: RgbColor,
    pub gutter_added: RgbColor,
    pub gutter_removed: RgbColor,
    pub gutter_changed: RgbColor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentPalette {
    pub brand: RgbColor,
    pub menu_bg: RgbColor,
    pub menu_active_bg: RgbColor,
    pub menu_fg: RgbColor,
    pub mode_normal_bg: RgbColor,
    pub mode_insert_bg: RgbColor,
    pub mode_visual_bg: RgbColor,
    pub mode_command_bg: RgbColor,
    pub mode_standard_bg: RgbColor,
    pub mode_fg: RgbColor,
    pub dirty: RgbColor,
    pub keyhint_key: RgbColor,
    pub keyhint_label: RgbColor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxPalette {
    pub keyword: RgbColor,
    pub string: RgbColor,
    pub comment: RgbColor,
    pub number: RgbColor,
    pub type_name: RgbColor,
    pub function: RgbColor,
    pub operator: RgbColor,
    pub constant: RgbColor,
    pub attribute: RgbColor,
    pub punctuation: RgbColor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub borders: BorderPalette,
    pub surface: SurfacePalette,
    pub diff: DiffPalette,
    pub accents: AccentPalette,
    pub syntax: SyntaxPalette,
}

/// Partial TOML representation of `theme.toml` / `themes/<name>.toml` supporting
/// arbitrary partial overrides over a base palette.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialTheme {
    pub meta: Option<PartialThemeMeta>,
    pub name: Option<String>,
    pub borders: Option<PartialBorderPalette>,
    pub surface: Option<PartialSurfacePalette>,
    pub diff: Option<PartialDiffPalette>,
    pub accents: Option<PartialAccentPalette>,
    pub syntax: Option<PartialSyntaxPalette>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialThemeMeta {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialBorderPalette {
    pub active: Option<RgbColor>,
    pub inactive: Option<RgbColor>,
    pub modal: Option<RgbColor>,
    pub chrome: Option<RgbColor>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialSurfacePalette {
    pub background: Option<RgbColor>,
    pub foreground: Option<RgbColor>,
    pub muted: Option<RgbColor>,
    pub gutter_fg: Option<RgbColor>,
    pub cursor_line: Option<RgbColor>,
    pub selection_bg: Option<RgbColor>,
    pub filler_fg: Option<RgbColor>,
    pub filler_char: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialDiffPalette {
    pub added_line_bg: Option<RgbColor>,
    pub added_inline_bg: Option<RgbColor>,
    pub removed_line_bg: Option<RgbColor>,
    pub removed_inline_bg: Option<RgbColor>,
    pub changed_line_bg: Option<RgbColor>,
    pub changed_inline_bg: Option<RgbColor>,
    pub gutter_added: Option<RgbColor>,
    pub gutter_removed: Option<RgbColor>,
    pub gutter_changed: Option<RgbColor>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialAccentPalette {
    pub brand: Option<RgbColor>,
    pub menu_bg: Option<RgbColor>,
    pub menu_active_bg: Option<RgbColor>,
    pub menu_fg: Option<RgbColor>,
    pub mode_normal_bg: Option<RgbColor>,
    pub mode_insert_bg: Option<RgbColor>,
    pub mode_visual_bg: Option<RgbColor>,
    pub mode_command_bg: Option<RgbColor>,
    pub mode_standard_bg: Option<RgbColor>,
    pub mode_fg: Option<RgbColor>,
    pub dirty: Option<RgbColor>,
    pub keyhint_key: Option<RgbColor>,
    pub keyhint_label: Option<RgbColor>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialSyntaxPalette {
    pub keyword: Option<RgbColor>,
    pub string: Option<RgbColor>,
    pub comment: Option<RgbColor>,
    pub number: Option<RgbColor>,
    pub type_name: Option<RgbColor>,
    pub function: Option<RgbColor>,
    pub operator: Option<RgbColor>,
    pub constant: Option<RgbColor>,
    pub attribute: Option<RgbColor>,
    pub punctuation: Option<RgbColor>,
}

impl Theme {
    /// Built-in default `btop-midnight` TrueColor theme inspired by `btop` + Catppuccin Mocha.
    pub fn btop_midnight() -> Self {
        let mut base = Self::hardcoded_btop_midnight();
        if let Ok(partial) = toml::from_str::<PartialTheme>(THEME_BTOP_MIDNIGHT) {
            base.apply_partial(partial);
        }
        base
    }

    fn hardcoded_btop_midnight() -> Self {
        Self {
            name: "btop-midnight".to_string(),
            borders: BorderPalette {
                active: RgbColor::new(0x89, 0xb4, 0xfa),   // #89b4fa
                inactive: RgbColor::new(0x45, 0x47, 0x5a), // #45475a
                modal: RgbColor::new(0xcb, 0xa6, 0xf7),    // #cba6f7
                chrome: RgbColor::new(0x58, 0x5b, 0x70),   // #585b70
            },
            surface: SurfacePalette {
                background: RgbColor::new(0x1e, 0x1e, 0x2e),   // #1e1e2e
                foreground: RgbColor::new(0xcd, 0xd6, 0xf4),   // #cdd6f4
                muted: RgbColor::new(0x7f, 0x84, 0x9c),        // #7f849c
                gutter_fg: RgbColor::new(0x6c, 0x70, 0x86),    // #6c7086
                cursor_line: RgbColor::new(0x2a, 0x2b, 0x3d),  // #2a2b3d
                selection_bg: RgbColor::new(0x45, 0x47, 0x5a), // #45475a
                filler_fg: RgbColor::new(0x3b, 0x3d, 0x52),    // #3b3d52
                filler_char: "╱".to_string(),
            },
            diff: DiffPalette {
                added_line_bg: RgbColor::new(0x1e, 0x3a, 0x2f),     // #1e3a2f
                added_inline_bg: RgbColor::new(0x2d, 0x6a, 0x4f),   // #2d6a4f
                removed_line_bg: RgbColor::new(0x3d, 0x1e, 0x2a),   // #3d1e2a
                removed_inline_bg: RgbColor::new(0x7f, 0x2b, 0x3e), // #7f2b3e
                changed_line_bg: RgbColor::new(0x2b, 0x2d, 0x42),   // #2b2d42
                changed_inline_bg: RgbColor::new(0x4a, 0x4e, 0x69), // #4a4e69
                gutter_added: RgbColor::new(0xa6, 0xe3, 0xa1),      // #a6e3a1
                gutter_removed: RgbColor::new(0xf3, 0x8b, 0xa8),    // #f38ba8
                gutter_changed: RgbColor::new(0xf9, 0xe2, 0xaf),    // #f9e2af
            },
            accents: AccentPalette {
                brand: RgbColor::new(0x89, 0xdc, 0xeb),            // #89dceb
                menu_bg: RgbColor::new(0x31, 0x32, 0x44),          // #313244
                menu_active_bg: RgbColor::new(0x89, 0xb4, 0xfa),   // #89b4fa
                menu_fg: RgbColor::new(0xcd, 0xd6, 0xf4),          // #cdd6f4
                mode_normal_bg: RgbColor::new(0x89, 0xb4, 0xfa),   // #89b4fa
                mode_insert_bg: RgbColor::new(0xa6, 0xe3, 0xa1),   // #a6e3a1
                mode_visual_bg: RgbColor::new(0xcb, 0xa6, 0xf7),   // #cba6f7
                mode_command_bg: RgbColor::new(0xf9, 0xe2, 0xaf),  // #f9e2af
                mode_standard_bg: RgbColor::new(0x74, 0xc7, 0xec), // #74c7ec
                mode_fg: RgbColor::new(0x11, 0x11, 0x1b),          // #11111b
                dirty: RgbColor::new(0xf9, 0xe2, 0xaf),            // #f9e2af
                keyhint_key: RgbColor::new(0x89, 0xb4, 0xfa),      // #89b4fa
                keyhint_label: RgbColor::new(0x93, 0x99, 0xb2),    // #9399b2
            },
            syntax: SyntaxPalette {
                keyword: RgbColor::new(0xcb, 0xa6, 0xf7),     // #cba6f7
                string: RgbColor::new(0xa6, 0xe3, 0xa1),      // #a6e3a1
                comment: RgbColor::new(0x6c, 0x70, 0x86),     // #6c7086
                number: RgbColor::new(0xfa, 0xb3, 0x87),      // #fab387
                type_name: RgbColor::new(0xf9, 0xe2, 0xaf),   // #f9e2af
                function: RgbColor::new(0x89, 0xb4, 0xfa),    // #89b4fa
                operator: RgbColor::new(0x89, 0xdc, 0xeb),    // #89dceb
                constant: RgbColor::new(0xf2, 0xcd, 0xcd),    // #f2cdcd
                attribute: RgbColor::new(0x74, 0xc7, 0xec),   // #74c7ec
                punctuation: RgbColor::new(0xa6, 0xad, 0xc8), // #a6adc8
            },
        }
    }

    /// Looks up one of the 5 bundled TrueColor themes by name (case-insensitive).
    pub fn bundled(name: &str) -> Option<Self> {
        let normalized = name.trim().to_ascii_lowercase();
        let src = match normalized.as_str() {
            "btop-midnight" | "btop" | "default" => THEME_BTOP_MIDNIGHT,
            "catppuccin-mocha" | "catppuccin" => THEME_CATPPUCCIN_MOCHA,
            "tokyonight" | "tokyo-night" => THEME_TOKYONIGHT,
            "gruvbox-dark" | "gruvbox" => THEME_GRUVBOX_DARK,
            "nord" => THEME_NORD,
            _ => return None,
        };
        let mut theme = Self::hardcoded_btop_midnight();
        let partial = toml::from_str::<PartialTheme>(src).ok()?;
        theme.apply_partial(partial);
        Some(theme)
    }

    /// Merges a partial TOML theme overlay into `self`.
    pub fn apply_partial(&mut self, partial: PartialTheme) {
        if let Some(meta) = partial.meta
            && let Some(name) = meta.name
            && !name.trim().is_empty()
        {
            self.name = name;
        } else if let Some(name) = partial.name
            && !name.trim().is_empty()
        {
            self.name = name;
        }

        if let Some(b) = partial.borders {
            if let Some(v) = b.active {
                self.borders.active = v;
            }
            if let Some(v) = b.inactive {
                self.borders.inactive = v;
            }
            if let Some(v) = b.modal {
                self.borders.modal = v;
            }
            if let Some(v) = b.chrome {
                self.borders.chrome = v;
            }
        }
        if let Some(s) = partial.surface {
            if let Some(v) = s.background {
                self.surface.background = v;
            }
            if let Some(v) = s.foreground {
                self.surface.foreground = v;
            }
            if let Some(v) = s.muted {
                self.surface.muted = v;
            }
            if let Some(v) = s.gutter_fg {
                self.surface.gutter_fg = v;
            }
            if let Some(v) = s.cursor_line {
                self.surface.cursor_line = v;
            }
            if let Some(v) = s.selection_bg {
                self.surface.selection_bg = v;
            }
            if let Some(v) = s.filler_fg {
                self.surface.filler_fg = v;
            }
            if let Some(v) = s.filler_char
                && !v.is_empty()
            {
                self.surface.filler_char = v;
            }
        }
        if let Some(d) = partial.diff {
            if let Some(v) = d.added_line_bg {
                self.diff.added_line_bg = v;
            }
            if let Some(v) = d.added_inline_bg {
                self.diff.added_inline_bg = v;
            }
            if let Some(v) = d.removed_line_bg {
                self.diff.removed_line_bg = v;
            }
            if let Some(v) = d.removed_inline_bg {
                self.diff.removed_inline_bg = v;
            }
            if let Some(v) = d.changed_line_bg {
                self.diff.changed_line_bg = v;
            }
            if let Some(v) = d.changed_inline_bg {
                self.diff.changed_inline_bg = v;
            }
            if let Some(v) = d.gutter_added {
                self.diff.gutter_added = v;
            }
            if let Some(v) = d.gutter_removed {
                self.diff.gutter_removed = v;
            }
            if let Some(v) = d.gutter_changed {
                self.diff.gutter_changed = v;
            }
        }
        if let Some(a) = partial.accents {
            if let Some(v) = a.brand {
                self.accents.brand = v;
            }
            if let Some(v) = a.menu_bg {
                self.accents.menu_bg = v;
            }
            if let Some(v) = a.menu_active_bg {
                self.accents.menu_active_bg = v;
            }
            if let Some(v) = a.menu_fg {
                self.accents.menu_fg = v;
            }
            if let Some(v) = a.mode_normal_bg {
                self.accents.mode_normal_bg = v;
            }
            if let Some(v) = a.mode_insert_bg {
                self.accents.mode_insert_bg = v;
            }
            if let Some(v) = a.mode_visual_bg {
                self.accents.mode_visual_bg = v;
            }
            if let Some(v) = a.mode_command_bg {
                self.accents.mode_command_bg = v;
            }
            if let Some(v) = a.mode_standard_bg {
                self.accents.mode_standard_bg = v;
            }
            if let Some(v) = a.mode_fg {
                self.accents.mode_fg = v;
            }
            if let Some(v) = a.dirty {
                self.accents.dirty = v;
            }
            if let Some(v) = a.keyhint_key {
                self.accents.keyhint_key = v;
            }
            if let Some(v) = a.keyhint_label {
                self.accents.keyhint_label = v;
            }
        }
        if let Some(syn) = partial.syntax {
            if let Some(v) = syn.keyword {
                self.syntax.keyword = v;
            }
            if let Some(v) = syn.string {
                self.syntax.string = v;
            }
            if let Some(v) = syn.comment {
                self.syntax.comment = v;
            }
            if let Some(v) = syn.number {
                self.syntax.number = v;
            }
            if let Some(v) = syn.type_name {
                self.syntax.type_name = v;
            }
            if let Some(v) = syn.function {
                self.syntax.function = v;
            }
            if let Some(v) = syn.operator {
                self.syntax.operator = v;
            }
            if let Some(v) = syn.constant {
                self.syntax.constant = v;
            }
            if let Some(v) = syn.attribute {
                self.syntax.attribute = v;
            }
            if let Some(v) = syn.punctuation {
                self.syntax.punctuation = v;
            }
        }
    }

    /// Parses a TOML theme overlay string and merges it into `self`.
    pub fn apply_toml_str(&mut self, toml_str: &str) -> Result<(), toml::de::Error> {
        let partial: PartialTheme = toml::from_str(toml_str)?;
        self.apply_partial(partial);
        Ok(())
    }

    /// Resolves a theme by name: first checks `<config_dir>/themes/<name>.toml`,
    /// then falls back to bundled themes.
    pub fn load_by_name(name: &str, config_dir: Option<&Path>) -> Result<Self, String> {
        let trimmed = name.trim();
        if let Some(dir) = config_dir {
            let candidate = dir.join("themes").join(format!("{trimmed}.toml"));
            if candidate.is_file() {
                let raw = fs::read_to_string(&candidate)
                    .map_err(|e| format!("failed to read {}: {e}", candidate.display()))?;
                let mut theme = Self::btop_midnight();
                theme.name = trimmed.to_string();
                theme
                    .apply_toml_str(&raw)
                    .map_err(|e| format!("invalid TOML in {}: {e}", candidate.display()))?;
                return Ok(theme);
            }
        }

        if let Some(bundled) = Self::bundled(trimmed) {
            return Ok(bundled);
        }

        Err(format!(
            "unknown theme \"{trimmed}\" (available: {})",
            BUNDLED_THEME_NAMES.join(", ")
        ))
    }

    /// Lists all available theme names: the 5 bundled themes followed by any custom
    /// `*.toml` themes discovered in `<config_dir>/themes/`.
    pub fn available_names(config_dir: Option<&Path>) -> Vec<String> {
        let mut names: Vec<String> = BUNDLED_THEME_NAMES
            .iter()
            .map(|s| (*s).to_string())
            .collect();

        if let Some(dir) = config_dir {
            let themes_dir = dir.join("themes");
            if let Ok(entries) = fs::read_dir(&themes_dir) {
                let mut custom: Vec<String> = entries
                    .flatten()
                    .filter_map(|entry| {
                        let path = entry.path();
                        if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                            path.file_stem()
                                .and_then(|s| s.to_str())
                                .map(str::to_string)
                        } else {
                            None
                        }
                    })
                    .filter(|n| !names.iter().any(|existing| existing.eq_ignore_ascii_case(n)))
                    .collect();
                custom.sort();
                names.extend(custom);
            }
        }

        names
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::btop_midnight()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_uses_expected_truecolor_palette() {
        let theme = Theme::default();
        assert_eq!(theme.name, "btop-midnight");
        assert_eq!(theme.borders.active.to_color(), Color::Rgb(0x89, 0xb4, 0xfa));
        assert_eq!(
            theme.surface.background.to_color(),
            Color::Rgb(0x1e, 0x1e, 0x2e)
        );
        assert_eq!(theme.surface.filler_char, "╱");
    }

    #[test]
    fn all_five_bundled_themes_parse_and_have_distinct_palettes() {
        for &name in BUNDLED_THEME_NAMES {
            let theme = Theme::bundled(name).expect("bundled theme should parse");
            assert_eq!(theme.name, name);
        }
        let tokyo = Theme::bundled("tokyonight").unwrap();
        let gruv = Theme::bundled("gruvbox-dark").unwrap();
        let nord = Theme::bundled("nord").unwrap();
        let mocha = Theme::bundled("catppuccin-mocha").unwrap();
        assert_ne!(tokyo.surface.background, gruv.surface.background);
        assert_ne!(nord.surface.background, mocha.surface.background);
    }

    #[test]
    fn partial_theme_toml_overrides_only_specified_colors_and_supports_shorthand_hex() {
        let mut theme = Theme::bundled("nord").unwrap();
        let orig_bg = theme.surface.background;
        theme
            .apply_toml_str(
                r##"
                [meta]
                name = "my-nord"

                [borders]
                active = "#ff0088"

                [surface]
                filler_char = "·"
                filler_fg = "#abc"
                "##,
            )
            .expect("apply partial theme");

        assert_eq!(theme.name, "my-nord");
        assert_eq!(theme.borders.active, RgbColor::new(0xff, 0x00, 0x88));
        assert_eq!(theme.surface.filler_fg, RgbColor::new(0xaa, 0xbb, 0xcc));
        assert_eq!(theme.surface.filler_char, "·");
        assert_eq!(theme.surface.background, orig_bg);
    }
}
