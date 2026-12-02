use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

pub use gpui_glass_ui::{
    GlassBackgroundPattern, GlassStyle, GlassTintPreset, DEFAULT_EDITOR_FONT,
    DEFAULT_GLASS_PATTERN_GRID_SIZE, DEFAULT_GLASS_PATTERN_OPACITY, MAX_GLASS_PATTERN_GRID_SIZE,
    MAX_GLASS_PATTERN_OPACITY, MIN_GLASS_PATTERN_GRID_SIZE, MIN_GLASS_PATTERN_OPACITY,
};

const CONFIG_FILE_NAME: &str = "rapid_notes_config.json";
pub const DEFAULT_AUTO_CENTER_DELAY_SECS: u32 = 60;
pub const MIN_AUTO_CENTER_DELAY_SECS: u32 = 5;
pub const MAX_AUTO_CENTER_DELAY_SECS: u32 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScrollModifier {
    #[default]
    Alt,
    Ctrl,
    Shift,
    CtrlAlt,
}

impl ScrollModifier {
    pub fn label(self) -> &'static str {
        match self {
            ScrollModifier::Alt => "Alt",
            ScrollModifier::Ctrl => "Ctrl",
            ScrollModifier::Shift => "Shift",
            ScrollModifier::CtrlAlt => "Ctrl+Alt",
        }
    }

    pub fn matches(self, m: gpui::Modifiers) -> bool {
        let ctrl = m.control || m.platform;
        match self {
            ScrollModifier::Alt => m.alt && !ctrl && !m.shift,
            ScrollModifier::Ctrl => ctrl && !m.alt && !m.shift,
            ScrollModifier::Shift => m.shift && !ctrl && !m.alt,
            ScrollModifier::CtrlAlt => ctrl && m.alt && !m.shift,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeybindSlot {
    ToggleGridView,
    PrevNote,
    NextNote,
    NewNote,
    DeleteNote,
    OpenSettings,
    HideWindow,
    ToggleAlwaysOnTop,
    CopyNote,
    ToggleChecklist,
    SearchNotes,
    FormatBold,
    FormatItalic,
    FormatCode,
}

impl KeybindSlot {
    pub const ALL_IN_APP: [Self; 14] = [
        Self::ToggleGridView,
        Self::PrevNote,
        Self::NextNote,
        Self::NewNote,
        Self::DeleteNote,
        Self::OpenSettings,
        Self::HideWindow,
        Self::ToggleAlwaysOnTop,
        Self::CopyNote,
        Self::ToggleChecklist,
        Self::SearchNotes,
        Self::FormatBold,
        Self::FormatItalic,
        Self::FormatCode,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ToggleGridView => "At-a-Glance Grid",
            Self::PrevNote => "Previous Note",
            Self::NextNote => "Next Note",
            Self::NewNote => "New Note",
            Self::DeleteNote => "Delete Current Note",
            Self::OpenSettings => "Open Settings",
            Self::HideWindow => "Hide to Tray / Exit Grid",
            Self::ToggleAlwaysOnTop => "Toggle Always on Top",
            Self::CopyNote => "Copy Note to Clipboard",
            Self::ToggleChecklist => "Toggle Checklist Item",
            Self::SearchNotes => "Search Notes",
            Self::FormatBold => "Format Bold",
            Self::FormatItalic => "Format Italic",
            Self::FormatCode => "Format Inline Code",
        }
    }

    pub fn default_shortcut(self) -> &'static str {
        match self {
            Self::ToggleGridView => "Alt+A",
            Self::PrevNote => "Alt+Left",
            Self::NextNote => "Alt+Right",
            Self::NewNote => "Ctrl+N",
            Self::DeleteNote => "Ctrl+Shift+D",
            Self::OpenSettings => "Ctrl+Comma",
            Self::HideWindow => "Escape",
            Self::ToggleAlwaysOnTop => "Alt+Shift+T",
            Self::CopyNote => "Ctrl+Shift+C",
            Self::ToggleChecklist => "Ctrl+L",
            Self::SearchNotes => "Ctrl+F",
            Self::FormatBold => "Ctrl+B",
            Self::FormatItalic => "Ctrl+I",
            Self::FormatCode => "Ctrl+E",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Keybinds {
    pub global_toggle_app: String,
    pub toggle_grid_view: String,
    pub scroll_switch_modifier: ScrollModifier,
    pub prev_note: String,
    pub next_note: String,
    pub new_note: String,
    pub delete_note: String,
    pub open_settings: String,
    pub hide_window: String,
    pub toggle_always_on_top: String,
    pub copy_note: String,
    pub toggle_checklist: String,
    pub search_notes: String,
    pub format_bold: String,
    pub format_italic: String,
    pub format_code: String,
}

impl Default for Keybinds {
    fn default() -> Self {
        Self {
            global_toggle_app: "Win+Shift+A".to_string(),
            toggle_grid_view: KeybindSlot::ToggleGridView.default_shortcut().to_string(),
            scroll_switch_modifier: ScrollModifier::Alt,
            prev_note: KeybindSlot::PrevNote.default_shortcut().to_string(),
            next_note: KeybindSlot::NextNote.default_shortcut().to_string(),
            new_note: KeybindSlot::NewNote.default_shortcut().to_string(),
            delete_note: KeybindSlot::DeleteNote.default_shortcut().to_string(),
            open_settings: KeybindSlot::OpenSettings.default_shortcut().to_string(),
            hide_window: KeybindSlot::HideWindow.default_shortcut().to_string(),
            toggle_always_on_top: KeybindSlot::ToggleAlwaysOnTop.default_shortcut().to_string(),
            copy_note: KeybindSlot::CopyNote.default_shortcut().to_string(),
            toggle_checklist: KeybindSlot::ToggleChecklist.default_shortcut().to_string(),
            search_notes: KeybindSlot::SearchNotes.default_shortcut().to_string(),
            format_bold: KeybindSlot::FormatBold.default_shortcut().to_string(),
            format_italic: KeybindSlot::FormatItalic.default_shortcut().to_string(),
            format_code: KeybindSlot::FormatCode.default_shortcut().to_string(),
        }
    }
}

impl Keybinds {
    pub fn get(&self, slot: KeybindSlot) -> &str {
        match slot {
            KeybindSlot::ToggleGridView => &self.toggle_grid_view,
            KeybindSlot::PrevNote => &self.prev_note,
            KeybindSlot::NextNote => &self.next_note,
            KeybindSlot::NewNote => &self.new_note,
            KeybindSlot::DeleteNote => &self.delete_note,
            KeybindSlot::OpenSettings => &self.open_settings,
            KeybindSlot::HideWindow => &self.hide_window,
            KeybindSlot::ToggleAlwaysOnTop => &self.toggle_always_on_top,
            KeybindSlot::CopyNote => &self.copy_note,
            KeybindSlot::ToggleChecklist => &self.toggle_checklist,
            KeybindSlot::SearchNotes => &self.search_notes,
            KeybindSlot::FormatBold => &self.format_bold,
            KeybindSlot::FormatItalic => &self.format_italic,
            KeybindSlot::FormatCode => &self.format_code,
        }
    }

    pub fn set(&mut self, slot: KeybindSlot, value: String) {
        match slot {
            KeybindSlot::ToggleGridView => self.toggle_grid_view = value,
            KeybindSlot::PrevNote => self.prev_note = value,
            KeybindSlot::NextNote => self.next_note = value,
            KeybindSlot::NewNote => self.new_note = value,
            KeybindSlot::DeleteNote => self.delete_note = value,
            KeybindSlot::OpenSettings => self.open_settings = value,
            KeybindSlot::HideWindow => self.hide_window = value,
            KeybindSlot::ToggleAlwaysOnTop => self.toggle_always_on_top = value,
            KeybindSlot::CopyNote => self.copy_note = value,
            KeybindSlot::ToggleChecklist => self.toggle_checklist = value,
            KeybindSlot::SearchNotes => self.search_notes = value,
            KeybindSlot::FormatBold => self.format_bold = value,
            KeybindSlot::FormatItalic => self.format_italic = value,
            KeybindSlot::FormatCode => self.format_code = value,
        }
    }

    pub fn reset_all(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OpenMonitor {
    #[default]
    MainMonitor,
    MouseMonitor,
}

impl OpenMonitor {
    pub fn label(self) -> &'static str {
        match self {
            OpenMonitor::MainMonitor => "Main Monitor",
            OpenMonitor::MouseMonitor => "Where Mouse Is",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteThemeOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glass_tint_color: Option<[u8; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glass_tint_opacity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_pattern: Option<GlassBackgroundPattern>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_pattern_opacity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_pattern_grid_size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_font_size: Option<f32>,
}

impl NoteThemeOverride {
    pub fn is_empty(&self) -> bool {
        self.glass_tint_color.is_none()
            && self.glass_tint_opacity.is_none()
            && self.background_pattern.is_none()
            && self.background_pattern_opacity.is_none()
            && self.background_pattern_grid_size.is_none()
            && self.editor_font.is_none()
            && self.editor_font_size.is_none()
    }

    pub fn clamp_values(&mut self) {
        if let Some(ref mut op) = self.glass_tint_opacity {
            *op = op.clamp(0.05, 1.0);
        }
        if let Some(ref mut op) = self.background_pattern_opacity {
            *op = op.clamp(MIN_GLASS_PATTERN_OPACITY, MAX_GLASS_PATTERN_OPACITY);
        }
        if let Some(ref mut sz) = self.background_pattern_grid_size {
            *sz = sz.clamp(MIN_GLASS_PATTERN_GRID_SIZE, MAX_GLASS_PATTERN_GRID_SIZE);
        }
        if let Some(ref mut font_sz) = self.editor_font_size {
            *font_sz = font_sz.clamp(10.0, 32.0);
        }
        if let Some(ref font) = self.editor_font {
            if font.trim().is_empty() {
                self.editor_font = None;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub window_pos: Option<[f32; 2]>,
    pub window_size: [f32; 2],
    pub settings_window_pos: Option<[f32; 2]>,
    pub note_appearance_window_pos: Option<[f32; 2]>,
    pub open_monitor: OpenMonitor,
    pub always_on_top: bool,
    pub start_hidden: bool,
    pub hide_on_focus_loss: bool,
    pub auto_center_enabled: bool,
    pub auto_center_delay_secs: u32,
    pub glass_tint_preset: GlassTintPreset,
    pub glass_tint_color: Option<[u8; 3]>,
    pub glass_tint_opacity: f32,
    pub background_pattern: GlassBackgroundPattern,
    pub background_pattern_opacity: f32,
    pub background_pattern_grid_size: f32,
    pub editor_font: String,
    pub editor_font_size: f32,
    pub markdown_highlighting: bool,
    pub inline_math: bool,
    pub always_show_chrome: bool,
    pub auto_delete_empty: bool,
    pub notes_dir: Option<String>,
    pub note_order: Vec<String>,
    pub active_note_file: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub note_themes: BTreeMap<String, NoteThemeOverride>,
    pub keybinds: Keybinds,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            window_pos: None,
            window_size: [580.0, 440.0],
            settings_window_pos: None,
            note_appearance_window_pos: None,
            open_monitor: OpenMonitor::MainMonitor,
            always_on_top: false,
            start_hidden: false,
            hide_on_focus_loss: true,
            auto_center_enabled: true,
            auto_center_delay_secs: DEFAULT_AUTO_CENTER_DELAY_SECS,
            glass_tint_preset: GlassTintPreset::System,
            glass_tint_color: None,
            glass_tint_opacity: 0.56,
            background_pattern: GlassBackgroundPattern::None,
            background_pattern_opacity: DEFAULT_GLASS_PATTERN_OPACITY,
            background_pattern_grid_size: DEFAULT_GLASS_PATTERN_GRID_SIZE,
            editor_font: DEFAULT_EDITOR_FONT.to_string(),
            editor_font_size: 15.0,
            markdown_highlighting: true,
            inline_math: true,
            always_show_chrome: false,
            auto_delete_empty: false,
            notes_dir: None,
            note_order: Vec::new(),
            active_note_file: None,
            note_themes: BTreeMap::new(),
            keybinds: Keybinds::default(),
        }
    }
}

impl AppConfig {
    pub fn exe_dir() -> PathBuf {
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(dir) = exe_path.parent() {
                return dir.to_path_buf();
            }
        }
        PathBuf::from(".")
    }

    pub fn config_path() -> PathBuf {
        Self::exe_dir().join(CONFIG_FILE_NAME)
    }

    pub fn default_notes_dir() -> PathBuf {
        Self::exe_dir().join("notes")
    }

    pub fn effective_notes_dir(&self) -> PathBuf {
        if let Some(ref custom) = self.notes_dir {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        Self::default_notes_dir()
    }

    pub fn clamp_values(&mut self) {
        self.window_size[0] = self.window_size[0].clamp(340.0, 1400.0);
        self.window_size[1] = self.window_size[1].clamp(260.0, 1000.0);
        self.auto_center_delay_secs = self
            .auto_center_delay_secs
            .clamp(MIN_AUTO_CENTER_DELAY_SECS, MAX_AUTO_CENTER_DELAY_SECS);
        self.glass_tint_opacity = self.glass_tint_opacity.clamp(0.05, 1.0);
        self.background_pattern_opacity = self
            .background_pattern_opacity
            .clamp(MIN_GLASS_PATTERN_OPACITY, MAX_GLASS_PATTERN_OPACITY);
        self.background_pattern_grid_size = self
            .background_pattern_grid_size
            .clamp(MIN_GLASS_PATTERN_GRID_SIZE, MAX_GLASS_PATTERN_GRID_SIZE);
        self.editor_font_size = self.editor_font_size.clamp(10.0, 32.0);
        if self.editor_font.trim().is_empty() {
            self.editor_font = DEFAULT_EDITOR_FONT.to_string();
        }
        self.note_themes.retain(|_, ov| {
            ov.clamp_values();
            !ov.is_empty()
        });
    }

    pub fn note_theme(&self, filename: &str) -> Option<&NoteThemeOverride> {
        self.note_themes.get(filename)
    }

    pub fn note_theme_mut(&mut self, filename: &str) -> &mut NoteThemeOverride {
        self.note_themes.entry(filename.to_string()).or_default()
    }

    pub fn prune_empty_note_theme(&mut self, filename: &str) {
        if self.note_themes.get(filename).is_some_and(NoteThemeOverride::is_empty) {
            self.note_themes.remove(filename);
        }
    }

    pub fn global_glass_style(&self, windows_is_light: bool) -> GlassStyle {
        GlassStyle::new(
            self.glass_tint_preset,
            self.glass_tint_opacity,
            windows_is_light,
        )
        .with_custom_tint_rgb(self.glass_tint_color)
        .with_pattern(self.background_pattern)
        .with_pattern_opacity(self.background_pattern_opacity)
        .with_pattern_grid_size(self.background_pattern_grid_size)
    }

    pub fn effective_glass_style_for_note(
        &self,
        filename: Option<&str>,
        windows_is_light: bool,
    ) -> GlassStyle {
        let ov = filename.and_then(|name| self.note_theme(name));
        let tint_color = ov
            .and_then(|o| o.glass_tint_color)
            .or(self.glass_tint_color);
        let tint_opacity = ov
            .and_then(|o| o.glass_tint_opacity)
            .unwrap_or(self.glass_tint_opacity);
        let pattern = ov
            .and_then(|o| o.background_pattern)
            .unwrap_or(self.background_pattern);
        let pattern_opacity = ov
            .and_then(|o| o.background_pattern_opacity)
            .unwrap_or(self.background_pattern_opacity);
        let pattern_grid_size = ov
            .and_then(|o| o.background_pattern_grid_size)
            .unwrap_or(self.background_pattern_grid_size);

        GlassStyle::new(
            self.glass_tint_preset,
            tint_opacity,
            windows_is_light,
        )
        .with_custom_tint_rgb(tint_color)
        .with_pattern(pattern)
        .with_pattern_opacity(pattern_opacity)
        .with_pattern_grid_size(pattern_grid_size)
    }

    pub fn effective_editor_font_for_note(&self, filename: Option<&str>) -> &str {
        filename
            .and_then(|name| self.note_theme(name))
            .and_then(|o| o.editor_font.as_deref())
            .filter(|f| !f.trim().is_empty())
            .unwrap_or(&self.editor_font)
    }

    pub fn effective_editor_font_size_for_note(&self, filename: Option<&str>) -> f32 {
        filename
            .and_then(|name| self.note_theme(name))
            .and_then(|o| o.editor_font_size)
            .unwrap_or(self.editor_font_size)
            .clamp(10.0, 32.0)
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(contents) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&contents) {
                cfg.clamp_values();
                return cfg;
            }
        }
        let default_cfg = Self::default();
        let _ = default_cfg.save();
        default_cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_defaults_and_roundtrip() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.editor_font, "Courier New");
        assert_eq!(cfg.keybinds.global_toggle_app, "Win+Shift+A");
        assert_eq!(cfg.keybinds.toggle_grid_view, "Alt+A");
        assert_eq!(cfg.keybinds.scroll_switch_modifier, ScrollModifier::Alt);
        assert!(cfg.hide_on_focus_loss);
        assert!(cfg.auto_center_enabled);
        assert_eq!(cfg.auto_center_delay_secs, DEFAULT_AUTO_CENTER_DELAY_SECS);
        assert!(!cfg.always_on_top);
        assert_eq!(cfg.open_monitor, OpenMonitor::MainMonitor);
        assert_eq!(cfg.glass_tint_color, None);
        assert_eq!(cfg.background_pattern, GlassBackgroundPattern::None);
        assert_eq!(cfg.background_pattern_opacity, DEFAULT_GLASS_PATTERN_OPACITY);
        assert_eq!(
            cfg.background_pattern_grid_size,
            DEFAULT_GLASS_PATTERN_GRID_SIZE
        );

        cfg.editor_font = "Consolas".to_string();
        cfg.editor_font_size = 18.0;
        cfg.open_monitor = OpenMonitor::MouseMonitor;
        cfg.auto_center_enabled = false;
        cfg.auto_center_delay_secs = 180;
        cfg.keybinds.toggle_grid_view = "Ctrl+G".to_string();
        cfg.glass_tint_opacity = 1.0;
        cfg.glass_tint_color = Some([28, 42, 64]);
        cfg.background_pattern = GlassBackgroundPattern::Dotted;
        cfg.background_pattern_opacity = 0.72;
        cfg.background_pattern_grid_size = 36.0;
        cfg.clamp_values();
        assert_eq!(cfg.glass_tint_opacity, 1.0);
        assert_eq!(cfg.background_pattern_opacity, 0.72);
        assert_eq!(cfg.background_pattern_grid_size, 36.0);
        assert_eq!(cfg.auto_center_delay_secs, 180);

        let json = serde_json::to_string(&cfg).expect("serialize config");
        let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize config");
        assert_eq!(parsed.editor_font, "Consolas");
        assert_eq!(parsed.editor_font_size, 18.0);
        assert_eq!(parsed.open_monitor, OpenMonitor::MouseMonitor);
        assert!(!parsed.auto_center_enabled);
        assert_eq!(parsed.auto_center_delay_secs, 180);
        assert_eq!(parsed.keybinds.toggle_grid_view, "Ctrl+G");
        assert_eq!(parsed.glass_tint_opacity, 1.0);
        assert_eq!(parsed.glass_tint_color, Some([28, 42, 64]));
        assert_eq!(parsed.background_pattern, GlassBackgroundPattern::Dotted);
        assert_eq!(parsed.background_pattern_opacity, 0.72);
        assert_eq!(parsed.background_pattern_grid_size, 36.0);

        let partial: AppConfig = serde_json::from_str(
            r#"{"editor_font_size": 99.0, "auto_center_delay_secs": 99999, "glass_tint_opacity": 1.5, "background_pattern_opacity": 5.0, "background_pattern_grid_size": 2.0, "keybinds": {"toggle_preview": "Ctrl+Shift+P"}}"#,
        )
        .expect("partial json");
        let mut clamped = partial;
        clamped.clamp_values();
        assert_eq!(clamped.editor_font_size, 32.0);
        assert_eq!(clamped.auto_center_delay_secs, MAX_AUTO_CENTER_DELAY_SECS);
        assert_eq!(clamped.glass_tint_opacity, 1.0);
        assert_eq!(clamped.glass_tint_color, None);
        assert_eq!(clamped.background_pattern, GlassBackgroundPattern::None);
        assert_eq!(
            clamped.background_pattern_opacity,
            MAX_GLASS_PATTERN_OPACITY
        );
        assert_eq!(
            clamped.background_pattern_grid_size,
            MIN_GLASS_PATTERN_GRID_SIZE
        );
        assert_eq!(clamped.keybinds.global_toggle_app, "Win+Shift+A");

        let mut below_min: AppConfig =
            serde_json::from_str(r#"{"auto_center_delay_secs": 0}"#).expect("below min json");
        below_min.clamp_values();
        assert_eq!(below_min.auto_center_delay_secs, MIN_AUTO_CENTER_DELAY_SECS);

        let legacy_partial: AppConfig = serde_json::from_str(r#"{"editor_font_size": 14.0}"#)
            .expect("legacy partial json");
        assert!(legacy_partial.auto_center_enabled);
        assert_eq!(
            legacy_partial.auto_center_delay_secs,
            DEFAULT_AUTO_CENTER_DELAY_SECS
        );
        assert_eq!(
            legacy_partial.background_pattern_opacity,
            DEFAULT_GLASS_PATTERN_OPACITY
        );
        assert_eq!(
            legacy_partial.background_pattern_grid_size,
            DEFAULT_GLASS_PATTERN_GRID_SIZE
        );
    }

    #[test]
    fn test_note_theme_overrides_inherit_clamp_and_prune() {
        let mut cfg = AppConfig::default();
        cfg.glass_tint_preset = GlassTintPreset::Dark;
        cfg.glass_tint_color = Some([10, 20, 30]);
        cfg.glass_tint_opacity = 0.56;
        cfg.background_pattern = GlassBackgroundPattern::Dotted;
        cfg.background_pattern_opacity = 0.45;
        cfg.background_pattern_grid_size = 24.0;
        cfg.editor_font = "Courier New".to_string();
        cfg.editor_font_size = 15.0;

        // Without overrides, note inherits global values
        let eff_default = cfg.effective_glass_style_for_note(Some("note-1.md"), false);
        assert_eq!(eff_default.tint_rgb(), [10, 20, 30]);
        assert_eq!(eff_default.opacity, 0.56);
        assert_eq!(eff_default.pattern, GlassBackgroundPattern::Dotted);
        assert_eq!(eff_default.pattern_opacity, 0.45);
        assert_eq!(eff_default.pattern_grid_size, 24.0);
        assert_eq!(cfg.effective_editor_font_for_note(Some("note-1.md")), "Courier New");
        assert_eq!(cfg.effective_editor_font_size_for_note(Some("note-1.md")), 15.0);

        // Partial override overrides only specified fields and clamps bounds
        {
            let ov = cfg.note_theme_mut("note-1.md");
            ov.glass_tint_color = Some([245, 240, 230]);
            ov.glass_tint_opacity = Some(2.0);
            ov.background_pattern = Some(GlassBackgroundPattern::Squared);
            ov.background_pattern_opacity = Some(3.0);
            ov.background_pattern_grid_size = Some(2.0);
            ov.editor_font = Some("Georgia".to_string());
            ov.editor_font_size = Some(80.0);
        }
        cfg.note_themes.insert("empty.md".to_string(), NoteThemeOverride::default());
        cfg.clamp_values();

        assert!(!cfg.note_themes.contains_key("empty.md"));
        let eff_ov = cfg.effective_glass_style_for_note(Some("note-1.md"), false);
        assert_eq!(eff_ov.tint_rgb(), [245, 240, 230]);
        assert_eq!(eff_ov.opacity, 1.0);
        assert!(eff_ov.is_light());
        assert_eq!(eff_ov.pattern, GlassBackgroundPattern::Squared);
        assert_eq!(eff_ov.pattern_opacity, MAX_GLASS_PATTERN_OPACITY);
        assert_eq!(eff_ov.pattern_grid_size, MIN_GLASS_PATTERN_GRID_SIZE);
        assert_eq!(cfg.effective_editor_font_for_note(Some("note-1.md")), "Georgia");
        assert_eq!(cfg.effective_editor_font_size_for_note(Some("note-1.md")), 32.0);

        // Other notes remain unaffected
        let eff_other = cfg.effective_glass_style_for_note(Some("note-2.md"), false);
        assert_eq!(eff_other.tint_rgb(), [10, 20, 30]);
        assert_eq!(eff_other.opacity, 0.56);
        assert_eq!(eff_other.pattern, GlassBackgroundPattern::Dotted);

        // Roundtrip serialization preserves per-note overrides
        let json = serde_json::to_string(&cfg).expect("serialize config with note_themes");
        let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize note_themes");
        assert_eq!(parsed.note_themes, cfg.note_themes);

        // Pruning after clearing overrides removes the entry
        if let Some(ov) = cfg.note_themes.get_mut("note-1.md") {
            *ov = NoteThemeOverride::default();
        }
        cfg.prune_empty_note_theme("note-1.md");
        assert!(!cfg.note_themes.contains_key("note-1.md"));
    }
}
