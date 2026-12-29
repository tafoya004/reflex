pub mod settings;
pub mod theme;

use std::fs;
use std::path::{Path, PathBuf};

use crate::input::keymap::Keymap;
use crate::io::fs::atomic_write_str;
use settings::Settings;
use theme::Theme;

/// Fully resolved configuration bundle loaded at startup from XDG / `$REFLEX_CONFIG_HOME` / `--config`,
/// with embedded defaults and non-fatal diagnostics for any invalid user TOML.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config_dir: PathBuf,
    pub reflex_toml_path: PathBuf,
    pub settings: Settings,
    pub keymap: Keymap,
    pub theme: Theme,
    pub warnings: Vec<String>,
}

impl Default for LoadedConfig {
    fn default() -> Self {
        let config_dir = resolve_config_dir(None);
        let reflex_toml_path = config_dir.join("reflex.toml");
        Self {
            config_dir,
            reflex_toml_path,
            settings: Settings::embedded_default(),
            keymap: Keymap::embedded_default(),
            theme: Theme::default(),
            warnings: Vec::new(),
        }
    }
}

/// Resolves the Reflex configuration directory following XDG precedence:
/// 1. Explicit `--config <PATH>` (if it points to a `.toml` file, uses its parent directory)
/// 2. `$REFLEX_CONFIG_HOME`
/// 3. `$XDG_CONFIG_HOME/reflex`
/// 4. `$HOME/.config/reflex` (or `%APPDATA%\reflex` on Windows)
pub fn resolve_config_dir(cli_override: Option<&Path>) -> PathBuf {
    if let Some(path) = cli_override {
        if path.extension().and_then(|e| e.to_str()) == Some("toml") {
            return path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
        }
        return path.to_path_buf();
    }

    if let Some(val) = std::env::var_os("REFLEX_CONFIG_HOME")
        && !val.is_empty()
    {
        return PathBuf::from(val);
    }

    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("reflex");
    }

    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join(".config").join("reflex");
    }

    if let Some(appdata) = std::env::var_os("APPDATA")
        && !appdata.is_empty()
    {
        return PathBuf::from(appdata).join("reflex");
    }

    PathBuf::from(".config").join("reflex")
}

/// Loads `reflex.toml`, `keymap.toml`, and theme files (`themes/<name>.toml` + `theme.toml` overlay)
/// from the resolved configuration directory. Never fails: invalid or missing files fall back
/// gracefully to embedded defaults and collect human-readable warnings.
pub fn load(cli_config: Option<&Path>, cli_theme_override: Option<&str>) -> LoadedConfig {
    let config_dir = resolve_config_dir(cli_config);
    let reflex_toml_path = match cli_config {
        Some(p) if p.extension().and_then(|e| e.to_str()) == Some("toml") => p.to_path_buf(),
        _ => config_dir.join("reflex.toml"),
    };

    let mut warnings = Vec::new();

    // 1. Load reflex.toml
    let mut settings = Settings::embedded_default();
    if reflex_toml_path.is_file() {
        match fs::read_to_string(&reflex_toml_path) {
            Ok(raw) => {
                if let Err(err) = settings.apply_toml_str(&raw) {
                    warnings.push(format!(
                        "Invalid TOML in {}: {err} (using defaults)",
                        reflex_toml_path.display()
                    ));
                }
            }
            Err(err) => {
                warnings.push(format!(
                    "Could not read {}: {err} (using defaults)",
                    reflex_toml_path.display()
                ));
            }
        }
    } else if let Some(explicit) = cli_config
        && explicit.extension().and_then(|e| e.to_str()) == Some("toml")
    {
        warnings.push(format!(
            "Config file not found: {} (using defaults)",
            explicit.display()
        ));
    }

    // Apply CLI `--theme` override before theme resolution so CLI always wins.
    if let Some(cli_theme) = cli_theme_override
        && !cli_theme.trim().is_empty()
    {
        settings.ui.theme = cli_theme.trim().to_string();
    }

    // 2. Load keymap.toml
    let mut keymap = Keymap::embedded_default();
    let keymap_path = config_dir.join("keymap.toml");
    if keymap_path.is_file() {
        match fs::read_to_string(&keymap_path) {
            Ok(raw) => match keymap.apply_toml_str(&raw) {
                Ok(km_warnings) => warnings.extend(km_warnings),
                Err(err) => {
                    warnings.push(format!(
                        "Invalid TOML in {}: {err} (using default keymap)",
                        keymap_path.display()
                    ));
                }
            },
            Err(err) => {
                warnings.push(format!(
                    "Could not read {}: {err} (using default keymap)",
                    keymap_path.display()
                ));
            }
        }
    }

    // 3. Resolve named theme (from <config_dir>/themes/<name>.toml or bundled themes)
    let mut theme = match Theme::load_by_name(&settings.ui.theme, Some(&config_dir)) {
        Ok(t) => t,
        Err(err) => {
            warnings.push(format!("{err} (falling back to btop-midnight)"));
            Theme::btop_midnight()
        }
    };

    // 4. Apply optional `<config_dir>/theme.toml` partial override on top of the selected theme.
    // If `--theme` was explicitly passed on the CLI, only apply `theme.toml` when no explicit CLI
    // theme override was given (so `--theme tokyonight` is never silently overridden by `theme.toml`).
    let theme_overlay_path = config_dir.join("theme.toml");
    if cli_theme_override.is_none() && theme_overlay_path.is_file() {
        match fs::read_to_string(&theme_overlay_path) {
            Ok(raw) => {
                if let Err(err) = theme.apply_toml_str(&raw) {
                    warnings.push(format!(
                        "Invalid TOML in {}: {err} (ignored)",
                        theme_overlay_path.display()
                    ));
                }
            }
            Err(err) => {
                warnings.push(format!(
                    "Could not read {}: {err}",
                    theme_overlay_path.display()
                ));
            }
        }
    }

    LoadedConfig {
        config_dir,
        reflex_toml_path,
        settings,
        keymap,
        theme,
        warnings,
    }
}

/// Atomically persists `settings` to `path` (`reflex.toml`), creating parent directories as needed.
pub fn save_settings(path: &Path, settings: &Settings) -> Result<(), String> {
    let serialized = settings
        .to_toml_string()
        .map_err(|e| format!("failed to serialize settings: {e}"))?;
    atomic_write_str(path, &serialized)
        .map(|_| ())
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{EditorModeKind, LayoutKind};
    use crate::config::theme::RgbColor;

    fn temp_config_dir(tag: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_config_test_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp config dir");
        dir
    }

    #[test]
    fn loads_partial_reflex_keymap_and_theme_overrides_from_config_dir() {
        let dir = temp_config_dir("full");
        fs::write(
            dir.join("reflex.toml"),
            r#"
            [editor]
            mode = "standard"
            soft_wrap = true

            [diff]
            ignore_whitespace = true
            fold_unchanged = true

            [ui]
            layout = "unified"
            theme = "gruvbox-dark"
            "#,
        )
        .expect("write reflex.toml");

        fs::write(
            dir.join("theme.toml"),
            r##"
            [borders]
            active = "#123456"
            "##,
        )
        .expect("write theme.toml");

        fs::write(
            dir.join("keymap.toml"),
            r#"
            [normal]
            "<space> t" = "ui.theme_next"
            "#,
        )
        .expect("write keymap.toml");

        let loaded = load(Some(&dir), None);
        assert!(loaded.warnings.is_empty(), "warnings: {:?}", loaded.warnings);
        assert_eq!(loaded.settings.editor.mode, EditorModeKind::Standard);
        assert!(loaded.settings.editor.soft_wrap);
        assert!(loaded.settings.diff.ignore_whitespace);
        assert!(loaded.settings.diff.fold_unchanged);
        assert_eq!(loaded.settings.ui.layout, LayoutKind::Unified);
        // Base palette came from gruvbox-dark, with borders.active overridden by theme.toml!
        assert_eq!(
            loaded.theme.surface.background,
            Theme::bundled("gruvbox-dark").unwrap().surface.background
        );
        assert_eq!(loaded.theme.borders.active, RgbColor::new(0x12, 0x34, 0x56));
        assert_eq!(
            loaded
                .keymap
                .bindings_for(crate::input::keymap::KeyContext::Normal)
                .get("<space> t")
                .map(String::as_str),
            Some("ui.theme_next")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gracefully_falls_back_with_warnings_on_broken_toml() {
        let dir = temp_config_dir("broken");
        fs::write(dir.join("reflex.toml"), "[editor\nnot valid toml ====").unwrap();
        fs::write(dir.join("keymap.toml"), "invalid {{{{").unwrap();
        fs::write(dir.join("theme.toml"), "[borders]\nactive = \"not-a-color\"").unwrap();

        let loaded = load(Some(&dir), None);
        assert_eq!(loaded.warnings.len(), 3, "warnings: {:?}", loaded.warnings);
        assert_eq!(loaded.settings, Settings::embedded_default());
        assert_eq!(loaded.theme, Theme::btop_midnight());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_custom_theme_from_themes_subdir_and_saves_settings_atomically() {
        let dir = temp_config_dir("custom_theme");
        fs::create_dir_all(dir.join("themes")).unwrap();
        fs::write(
            dir.join("themes").join("solarized-mini.toml"),
            r##"
            [meta]
            name = "solarized-mini"

            [surface]
            background = "#002b36"
            foreground = "#839496"
            "##,
        )
        .unwrap();

        let available = Theme::available_names(Some(&dir));
        assert!(available.contains(&"solarized-mini".to_string()));
        assert!(available.contains(&"tokyonight".to_string()));

        let loaded = load(Some(&dir), Some("solarized-mini"));
        assert!(loaded.warnings.is_empty(), "warnings: {:?}", loaded.warnings);
        assert_eq!(loaded.theme.name, "solarized-mini");
        assert_eq!(loaded.theme.surface.background, RgbColor::new(0x00, 0x2b, 0x36));

        let save_path = dir.join("reflex.toml");
        save_settings(&save_path, &loaded.settings).expect("save settings");
        let reloaded = load(Some(&dir), None);
        assert_eq!(reloaded.settings.ui.theme, "solarized-mini");

        let _ = fs::remove_dir_all(&dir);
    }
}
