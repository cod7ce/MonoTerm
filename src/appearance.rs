//! Shared workspace appearance preferences.
//!
//! Colors are packed RGB (`0xRRGGBB`); alpha and the native glass effect are
//! separate so callers can apply them to the window rather than its text.

use serde::{Deserialize, Deserializer, Serialize};

use crate::workspace_theme::{WorkspaceColors, WorkspaceTheme};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[serde(alias = "System")]
    System,
    #[default]
    #[serde(alias = "Dark")]
    Dark,
    #[serde(alias = "Light")]
    Light,
}

impl Theme {
    pub fn is_dark(self, system_is_dark: bool) -> bool {
        match self {
            Self::System => system_is_dark,
            Self::Dark => true,
            Self::Light => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
    pub workspace_theme: WorkspaceTheme,
    #[serde(deserialize_with = "deserialize_accent")]
    pub accent: Option<u32>,
    #[serde(alias = "focused_glass")]
    pub glass: bool,
    // The old layout switch also determined whether the terminal had a gutter.
    #[serde(alias = "focused_layout")]
    pub inset: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            workspace_theme: WorkspaceTheme::Default,
            accent: None,
            glass: true,
            inset: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub shell: u32,
    pub panel: u32,
    pub terminal: u32,
    pub selected: u32,
    pub border: u32,
    pub divider: u32,
    pub text: u32,
    pub muted: u32,
    pub subtle: u32,
    pub accent: u32,
    /// Herdr sidebar branch, agent type and agent-context text.
    pub sidebar_detail: u32,
    /// Herdr sidebar linked-worktree row titles.
    pub sidebar_child: u32,
    /// Configured opacity in 0..=1. Light themes are always fully opaque.
    pub alpha: f32,
    /// Whether the host should enable its native glass effect.
    pub glass: bool,
    pub inset: bool,
    /// Herdr rows over an opaque-enough material keep full selection contrast.
    rows: bool,
}

impl Palette {
    pub fn terminal_alpha(self) -> f32 {
        if !self.glass {
            1.0
        } else {
            // The card is 40% ink over the shell tint. GPUI paints both as one
            // material rather than stacking translucent quads (additive alpha).
            0.4 + 0.6 * self.alpha
        }
    }

    pub fn terminal_material_color(self) -> u32 {
        if self.glass {
            mix_rgb(self.shell, self.terminal, 0.4 / self.terminal_alpha())
        } else {
            self.terminal
        }
    }

    pub fn herdr_sidebar(self) -> Self {
        Self { rows: true, ..self }
    }

    pub fn tab_background(self, selected: bool, hovered: bool) -> u32 {
        let alpha = match (selected, hovered, self.dark) {
            (true, true, true) => 42,
            (true, false, true) => 32,
            (false, true, true) => 12,
            (true, true, false) => 46,
            (true, false, false) => 36,
            (false, true, false) => 15,
            (false, false, _) => 0,
        };
        // The pinned renderer adds layer alpha. Leave part of the backdrop
        // visible even when the configured surround is almost opaque.
        let alpha = if !self.rows && self.dark && self.alpha < 1.0 {
            let remaining = (1.0 - self.alpha) * 255.0;
            let fraction = if selected {
                if hovered { 0.6 } else { 0.45 }
            } else {
                0.17
            };
            alpha.min((remaining * fraction).round() as u32)
        } else {
            alpha
        };
        // A small foreground mix keeps custom very dark/light accents visible.
        (mix_rgb(self.accent, self.text, 0.12) << 8) | alpha
    }

    /// Tree guides sit above the faint border but below row text.
    pub fn tree_guide(self) -> u32 {
        mix_rgb(self.border, self.muted, 0.4)
    }

    /// Section headings sit below row detail text in emphasis.
    pub fn section_heading(self) -> u32 {
        mix_rgb(self.muted, 0x000000, 0.18)
    }

    /// Momentary hover treatment shared by buttons, rows and menu actions.
    pub fn control_hover(self) -> u32 {
        let alpha = if self.dark { 12 } else { 15 };
        (mix_rgb(self.accent, self.text, 0.12) << 8) | alpha
    }

    /// Momentary pressed treatment; it never survives activation.
    pub fn control_pressed(self) -> u32 {
        let alpha = if self.dark { 32 } else { 36 };
        (mix_rgb(self.accent, self.text, 0.12) << 8) | alpha
    }

    /// Persistent selection on opaque panels, matching selected tab rows.
    /// Tab rows use `tab_background` for the transparent surround's alpha cap.
    pub fn control_selected(self, hovered: bool) -> u32 {
        let alpha = match (hovered, self.dark) {
            (false, true) => 32,
            (true, true) => 42,
            (false, false) => 36,
            (true, false) => 46,
        };
        (mix_rgb(self.accent, self.text, 0.12) << 8) | alpha
    }
}

fn mix_rgb(base: u32, tint: u32, amount: f32) -> u32 {
    let channel = |shift: u32| {
        let base = ((base >> shift) & 0xff_u32) as f32;
        let tint = ((tint >> shift) & 0xff_u32) as f32;
        (base + (tint - base) * amount).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

impl Appearance {
    pub fn palette(&self, system_is_dark: bool) -> Palette {
        let dark = self.theme.is_dark(system_is_dark);
        let WorkspaceColors {
            surface,
            panel,
            solid,
            text,
            accent,
            link,
        } = self.workspace_theme.colors(dark);
        let glass = dark && self.glass;
        let border = mix_rgb(surface, text, 0.12);
        Palette {
            dark,
            inset: self.inset,
            shell: surface,
            panel: solid,
            terminal: if glass { panel } else { solid },
            selected: mix_rgb(surface, accent, 0.18),
            border,
            divider: border,
            text,
            muted: mix_rgb(surface, text, 0.72),
            subtle: mix_rgb(surface, text, 0.54),
            accent: self.accent.unwrap_or(accent),
            sidebar_detail: link,
            sidebar_child: mix_rgb(link, text, 0.5),
            alpha: if glass { 0.8 } else { 1.0 },
            glass,
            rows: false,
        }
    }

    /// Resolve the app-specific file without accessing the filesystem.
    pub fn config_path() -> io::Result<PathBuf> {
        Ok(config_directory()?.join("appearance.json"))
    }

    /// Missing, unreadable, or malformed preferences safely use all defaults.
    /// A missing file is normal first-run behavior; other errors are returned
    /// as a diagnostic. This does not create or repair a preferences file.
    pub fn load() -> (Self, Option<String>) {
        let path = match Self::config_path() {
            Ok(path) => path,
            Err(error) => return (Self::default(), Some(error.to_string())),
        };
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Err(error) => {
                return (
                    Self::default(),
                    Some(format!("Could not read {}: {error}", path.display())),
                );
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(appearance) => (appearance, None),
            Err(error) => (
                Self::default(),
                Some(format!("Could not decode {}: {error}", path.display())),
            ),
        }
    }

    /// Save a normalized snapshot using a flushed temporary file in the same
    /// directory followed by an atomic rename. All save failures are returned;
    /// a failed write leaves the previous preferences file intact.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path().map_err(|error| error.to_string())?;
        let mut bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("Could not encode appearance: {error}"))?;
        bytes.push(b'\n');
        write_atomic(&path, &bytes)
            .map_err(|error| format!("Could not save {}: {error}", path.display()))
    }
}

fn deserialize_accent<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    Option::<u32>::deserialize(deserializer).map(|color| color.map(|v| v.min(0xffffff)))
}

pub fn parse_accent(text: &str) -> Option<u32> {
    let text = text.trim().strip_prefix('#').unwrap_or(text.trim());
    (text.len() == 6 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(text, 16).ok())
        .flatten()
}

/// `MONOTERM_CONFIG_DIR`, when set, replaces the entire config directory.
/// An empty override is an error, avoiding accidental use of real settings
/// by an incorrectly configured GUI test.
pub(crate) fn config_directory() -> io::Result<PathBuf> {
    match env::var_os("MONOTERM_CONFIG_DIR") {
        Some(directory) if !directory.is_empty() => Ok(PathBuf::from(directory)),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "MONOTERM_CONFIG_DIR must not be empty",
        )),
        None => {
            let home = env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not configured"))?;
            Ok(PathBuf::from(home).join("Library/Application Support/MonoTerm"))
        }
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let directory = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "preferences need a directory")
    })?;
    fs::create_dir_all(directory)?;

    // create_new prevents concurrent saves (or stale files after a crash) from
    // sharing a temporary file. The final successful rename wins.
    for _ in 0..128 {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temporary = directory.join(format!(
            ".preferences.{}.{}.tmp",
            std::process::id(),
            sequence
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(&temporary) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a temporary preferences file",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_and_inset_preferences_round_trip_legacy_geometry() {
        let legacy: Appearance = serde_json::from_str(r#"{"focused_layout":false,"focused_glass":false,"theme":"system","workspace_theme":"harbor","accent":1122867}"#).unwrap();
        assert!(!legacy.inset);
        assert!(!legacy.glass);
        assert_eq!(legacy.accent, Some(0x112233));
        let current: Appearance = serde_json::from_value(serde_json::json!({"theme":"light","workspace_theme":"harbor","glass":false,"inset":true,"accent":null})).unwrap();
        assert_eq!(current.theme, Theme::Light);
        assert_eq!(current.workspace_theme, WorkspaceTheme::Harbor);
        assert!(current.inset);
        assert!(!current.glass);
        let serialized = serde_json::to_value(current).unwrap();
        assert!(serialized.get("focused_layout").is_none());
        assert!(serialized.get("focused_glass").is_none());
        assert_eq!(
            serde_json::from_value::<Appearance>(serialized).unwrap(),
            current
        );
        assert_eq!(
            serde_json::from_str::<Appearance>("{}").unwrap(),
            Appearance::default()
        );
    }

    #[test]
    fn every_workspace_theme_has_paired_schemes_and_independent_glass() {
        assert_eq!(WorkspaceTheme::ALL.len(), 11);
        for theme in WorkspaceTheme::ALL {
            for dark in [false, true] {
                for glass in [false, true] {
                    let appearance = Appearance {
                        theme: Theme::System,
                        workspace_theme: theme,
                        glass,
                        ..Appearance::default()
                    };
                    let palette = appearance.palette(dark);
                    let colors = theme.colors(dark);
                    assert_eq!((palette.shell, palette.text), (colors.surface, colors.text));
                    assert_eq!(palette.accent, colors.accent);
                    assert_eq!(
                        palette.terminal,
                        if dark && glass {
                            colors.panel
                        } else {
                            colors.solid
                        }
                    );
                    assert_eq!(palette.glass, dark && glass);
                    assert_eq!(
                        palette.terminal_alpha(),
                        if dark && glass { 0.88 } else { 1.0 }
                    );
                    assert_eq!(palette.shell_inset() > 0.0, appearance.inset);
                    assert_eq!(palette.shell_radius() > 0.0, appearance.inset);
                    let flat = Appearance {
                        inset: false,
                        ..appearance
                    }
                    .palette(dark);
                    assert_eq!(
                        flat,
                        Palette {
                            inset: false,
                            ..palette
                        }
                    );
                    assert_eq!((flat.shell_inset(), flat.shell_radius()), (0.0, 0.0));
                }
            }
        }
    }

    #[test]
    fn custom_accent_and_invalid_accent_text_are_handled() {
        let mut appearance = Appearance {
            accent: parse_accent(" #abcdef "),
            ..Appearance::default()
        };
        assert_eq!(appearance.palette(true).accent, 0xabcdef);
        appearance.accent = parse_accent("#abc");
        assert_eq!(
            appearance.palette(true).accent,
            appearance.workspace_theme.colors(true).accent
        );
    }
    #[test]
    fn section_headings_are_dimmer_than_muted_text() {
        let channels = |color: u32| ((color >> 16) & 0xff) + ((color >> 8) & 0xff) + (color & 0xff);
        for theme in [Theme::Dark, Theme::Light] {
            let palette = Appearance {
                theme,
                ..Appearance::default()
            }
            .palette(true);
            assert!(channels(palette.section_heading()) < channels(palette.muted));
        }
    }
    #[test]
    fn control_states_share_the_tab_selection_family() {
        for theme in [Theme::Dark, Theme::Light] {
            let appearance = Appearance {
                theme,
                glass: false,
                ..Appearance::default()
            };
            let p = appearance.palette(true);
            let hover = p.control_hover() & 0xff;
            let pressed = p.control_pressed() & 0xff;
            let selected = p.control_selected(false) & 0xff;
            let selected_hover = p.control_selected(true) & 0xff;
            assert!(hover < pressed && pressed < selected_hover);
            assert_eq!(selected, pressed);
            assert!(selected < selected_hover);
            assert_eq!(p.tab_background(true, false), p.control_selected(false));
            assert_eq!(p.tab_background(true, true), p.control_selected(true));
        }
    }
    #[test]
    fn tree_guides_are_clearer_than_borders_without_matching_text() {
        for theme in [Theme::Dark, Theme::Light] {
            let palette = Appearance {
                theme,
                glass: false,
                ..Appearance::default()
            }
            .palette(true);
            let channel = |color: u32| ((color >> 8) & 0xff) as i32;
            let guide = channel(palette.tree_guide());
            let border = channel(palette.border);
            let muted = channel(palette.muted);
            assert!(guide > border.min(muted) && guide < border.max(muted));
            assert!((guide - channel(palette.shell)).abs() >= 20);
            assert!((guide - muted).abs() >= 20);
        }
    }
}
