use crate::config::{AppConfig, KeybindSlot, OpenMonitor, ScrollModifier};
use crate::keybinds::capture_shortcut_from_keystroke;
use gpui::{
    AnyElement, App, AppContext as _, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_glass_ui::{
    discover_installed_fonts, editor_font, format_hex_rgb, glass_surface_container, parse_hex_rgb,
    ui_font, GlassBackgroundPattern, GlassButton, GlassCard, GlassCheckbox, GlassColorPicker,
    GlassIconKind, GlassKeybindRow, GlassListRow, GlassSegmentedControl, GlassSliderRow,
    GlassStatusPill, GlassStyle, GlassTabBar, GlassTabItem, GlassTextInput, GlassTitlebar,
    GlassToggleRow, KeybindRowAction, SystemFontOption, MAX_GLASS_PATTERN_GRID_SIZE,
    MIN_GLASS_PATTERN_GRID_SIZE,
};
use std::collections::HashMap;
use std::rc::Rc;

pub const OPTIONS_WINDOW_TITLE: &str = "Rapid Notes Settings";
pub const OPTIONS_WINDOW_WIDTH: f32 = 524.0;
pub const OPTIONS_WINDOW_HEIGHT: f32 = 568.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Editor,
    Appearance,
    Keybinds,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingTarget {
    GlobalToggle,
    InApp(KeybindSlot),
}

pub enum SettingsAction {
    FontChanged(String),
    FontSizeChanged(f32),
    CenterWindow,
    ApplyNotesDir(String),
    OpenNotesFolder,
    ApplyGlobalHotkey(String),
    ApplyInAppKeybind(KeybindSlot, String),
    ResetAllKeybinds,
    ToggleMarkdownHighlight(bool),
    ToggleInlineMath(bool),
    ToggleAlwaysShowChrome(bool),
    SetScrollModifier(ScrollModifier),
    SetOpenMonitor(OpenMonitor),
    ToggleStartHidden(bool),
    ToggleHideOnFocusLoss(bool),
    ToggleAutoDeleteEmpty(bool),
    SetTintPreset(gpui_glass_ui::GlassTintPreset),
    SetTintColor(Option<[u8; 3]>),
    SetTintOpacity(f32),
    SetBackgroundPattern(GlassBackgroundPattern),
    SetBackgroundPatternOpacity(f32),
    SetBackgroundPatternGridSize(f32),
    SetWindowWidth(f32),
    SetWindowHeight(f32),
    RecordingChanged(Option<RecordingTarget>),
    WindowClosed(Option<[i32; 2]>),
}

pub struct SettingsSharedState {
    pub config: AppConfig,
    pub active_notes_dir: String,
    pub glass_style: GlassStyle,
    pub global_hotkey_feedback: Option<(String, bool)>,
    pub in_app_keybind_feedback: Option<(String, bool)>,
    pub active_tab: SettingsTab,
    pub recording_target: Option<RecordingTarget>,
}

pub struct SettingsWindowView {
    focus_handle: FocusHandle,
    installed_fonts: Vec<SystemFontOption>,
    notes_dir_input: Entity<GlassTextInput>,
    global_hotkey_input: Entity<GlassTextInput>,
    tint_hex_input: Entity<GlassTextInput>,
    in_app_keybind_inputs: HashMap<KeybindSlot, Entity<GlassTextInput>>,
    pub state: SettingsSharedState,
    hwnd: Option<isize>,
    on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)>,
}

impl SettingsWindowView {
    pub fn new(
        state: SettingsSharedState,
        hwnd: Option<isize>,
        on_action: impl Fn(SettingsAction, &mut Window, &mut App) + 'static,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)> = Rc::new(on_action);
        let palette = state.glass_style.palette();
        let initial_hex = format_hex_rgb(state.glass_style.tint_rgb());
        let notes_dir_input = cx.new(|cx| {
            GlassTextInput::new("Notes directory...", state.active_notes_dir.clone(), palette, cx)
        });
        let global_hotkey_input = cx.new(|cx| {
            GlassTextInput::new(
                "Win+Shift+A",
                state.config.keybinds.global_toggle_app.clone(),
                palette,
                cx,
            )
        });
        let tint_hex_input = cx.new(|cx| {
            let on_action_change = Rc::clone(&on_action);
            let on_action_submit = Rc::clone(&on_action);
            GlassTextInput::new("#RRGGBB", initial_hex, palette, cx)
                .on_change(move |raw, window, cx| {
                    let trimmed = raw.trim();
                    let body = trimmed.strip_prefix('#').unwrap_or(trimmed);
                    if body.len() == 6 {
                        if let Some(rgb) = parse_hex_rgb(trimmed) {
                            on_action_change(SettingsAction::SetTintColor(Some(rgb)), window, cx);
                        }
                    }
                })
                .on_submit(move |raw, window, cx| {
                    if let Some(rgb) = parse_hex_rgb(raw) {
                        on_action_submit(SettingsAction::SetTintColor(Some(rgb)), window, cx);
                    }
                })
        });
        let mut in_app_keybind_inputs = HashMap::new();
        for slot in KeybindSlot::ALL_IN_APP {
            let val = state.config.keybinds.get(slot).to_string();
            let def = slot.default_shortcut();
            let input = cx.new(|cx| GlassTextInput::new(def, val, palette, cx));
            in_app_keybind_inputs.insert(slot, input);
        }

        Self {
            focus_handle: cx.focus_handle(),
            installed_fonts: discover_installed_fonts(),
            notes_dir_input,
            global_hotkey_input,
            tint_hex_input,
            in_app_keybind_inputs,
            state,
            hwnd,
            on_action,
        }
    }

    pub fn sync_from_state(&mut self, next: SettingsSharedState, cx: &mut gpui::Context<Self>) {
        let palette = next.glass_style.palette();
        let target_rgb = next.glass_style.tint_rgb();
        self.notes_dir_input.update(cx, |inp, cx| {
            inp.set_palette(palette, cx);
            if inp.text() != next.active_notes_dir {
                inp.set_text(next.active_notes_dir.clone(), cx);
            }
        });
        self.global_hotkey_input.update(cx, |inp, cx| {
            inp.set_palette(palette, cx);
            if inp.text() != next.config.keybinds.global_toggle_app {
                inp.set_text(next.config.keybinds.global_toggle_app.clone(), cx);
            }
        });
        self.tint_hex_input.update(cx, |inp, cx| {
            inp.set_palette(palette, cx);
            if parse_hex_rgb(inp.text()) != Some(target_rgb) {
                inp.set_text(format_hex_rgb(target_rgb), cx);
            }
        });
        for slot in KeybindSlot::ALL_IN_APP {
            if let Some(input) = self.in_app_keybind_inputs.get(&slot) {
                let target = next.config.keybinds.get(slot).to_string();
                input.update(cx, |inp, cx| {
                    inp.set_palette(palette, cx);
                    if inp.text() != target {
                        inp.set_text(target, cx);
                    }
                });
            }
        }
        let current_tab = self.state.active_tab;
        self.state = next;
        self.state.active_tab = current_tab;
        cx.notify();
    }

    fn emit(&self, action: SettingsAction, window: &mut Window, cx: &mut App) {
        (self.on_action)(action, window, cx);
    }

    fn close_self(&self, window: &mut Window, cx: &mut App) {
        let pos = gpui_glass_ui::get_window_pos_px(self.hwnd);
        self.emit(SettingsAction::WindowClosed(pos), window, cx);
        window.remove_window();
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(target) = self.state.recording_target {
            let distinguish_sides = matches!(target, RecordingTarget::GlobalToggle);
            if let Some(raw) = capture_shortcut_from_keystroke(&event.keystroke, distinguish_sides) {
                self.state.recording_target = None;
                self.emit(SettingsAction::RecordingChanged(None), window, cx);
                if raw != "ESCAPE_CANCEL" {
                    match target {
                        RecordingTarget::GlobalToggle => {
                            self.global_hotkey_input
                                .update(cx, |i, cx| i.set_text(raw.clone(), cx));
                            self.emit(SettingsAction::ApplyGlobalHotkey(raw), window, cx);
                        }
                        RecordingTarget::InApp(slot) => {
                            if let Some(inp) = self.in_app_keybind_inputs.get(&slot) {
                                inp.update(cx, |i, cx| i.set_text(raw.clone(), cx));
                            }
                            self.emit(SettingsAction::ApplyInAppKeybind(slot, raw), window, cx);
                        }
                    }
                }
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }

        if event.keystroke.key == "escape"
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
        {
            self.close_self(window, cx);
            cx.stop_propagation();
        }
    }
}

impl Focusable for SettingsWindowView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsWindowView {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let p = self.state.glass_style.palette();
        let active_tab = self.state.active_tab;
        let entity = cx.entity().clone();

        let tabs = vec![
            GlassTabItem::new(SettingsTab::Editor, "Editor").with_icon(GlassIconKind::Document),
            GlassTabItem::new(SettingsTab::Appearance, "Appearance").with_icon(GlassIconKind::Layers),
            GlassTabItem::new(SettingsTab::Keybinds, "Keybinds").with_icon(GlassIconKind::Keyboard),
            GlassTabItem::new(SettingsTab::System, "System").with_icon(GlassIconKind::Sliders),
        ];

        let body: AnyElement = match active_tab {
            SettingsTab::Editor => self.render_editor_tab(p, cx),
            SettingsTab::Appearance => self.render_appearance_tab(p, cx),
            SettingsTab::Keybinds => self.render_keybinds_tab(p, cx),
            SettingsTab::System => self.render_system_tab(p, cx),
        };

        glass_surface_container(&self.state.glass_style)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                GlassTitlebar::new(OPTIONS_WINDOW_TITLE, p)
                    .with_badge(GlassIconKind::AppBadge)
                    .on_close({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |view, cx| view.close_self(window, cx));
                        }
                    }),
            )
            .child(
                div().px(px(16.0)).pt(px(10.0)).pb(px(10.0)).child(
                    GlassTabBar::new("rn_settings_tabs", tabs, active_tab, p).on_change({
                        let entity = entity.clone();
                        move |tab, _, cx| {
                            entity.update(cx, |view, cx| {
                                view.state.active_tab = tab;
                                cx.notify();
                            });
                        }
                    }),
                ),
            )
            .child(
                div()
                    .id("settings_scroll_body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .pb(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(body),
            )
    }
}

impl SettingsWindowView {
    fn render_editor_tab(
        &self,
        p: gpui_glass_ui::GlassPalette,
        _cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let cfg = &self.state.config;
        let on_action = self.on_action.clone();

        let font_rows = self.installed_fonts.iter().enumerate().map(|(idx, opt)| {
            let is_active = cfg.editor_font.eq_ignore_ascii_case(&opt.name);
            let meta = if is_active {
                "Active"
            } else if opt.is_monospace {
                "Monospace"
            } else {
                "Proportional"
            };
            let name = opt.name.clone();
            let on_action = on_action.clone();
            GlassListRow::new(SharedString::from(format!("font_row_{idx}")), p, opt.name.clone())
                .secondary_right(meta)
                .active(is_active)
                .on_click(move |_, window, cx| {
                    if !is_active {
                        on_action(SettingsAction::FontChanged(name.clone()), window, cx);
                    }
                })
        });

        let notes_dir_input = self.notes_dir_input.clone();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                GlassCard::new(p)
                    .title("Typography & Font")
                    .child(
                        div()
                            .pb(px(4.0))
                            .font(ui_font(false))
                            .text_size(px(12.0))
                            .text_color(p.secondary_text)
                            .child(format!("Active Font: {}", cfg.editor_font)),
                    )
                    .child(div().flex().flex_col().gap(px(4.0)).children(font_rows))
                    .child(div().h(px(8.0)))
                    .child(
                        GlassSliderRow::new(
                            "slider_font_size",
                            "Editor Text Size",
                            cfg.editor_font_size,
                            10.0,
                            32.0,
                            1.0,
                            " px",
                            p,
                        )
                        .on_change({
                            let on_action = on_action.clone();
                            move |val, window, cx| {
                                on_action(SettingsAction::FontSizeChanged(val), window, cx);
                            }
                        }),
                    )
                    .child(div().h(px(6.0)))
                    .child(
                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(p.input_fill)
                            .border_1()
                            .border_color(p.card_stroke)
                            .font(editor_font(&cfg.editor_font, false, false))
                            .text_size(px(cfg.editor_font_size.clamp(11.0, 20.0)))
                            .text_color(p.primary_text)
                            .child("Preview: # Rapid Notes — **bold** *italic* `2 + 2 = 4`"),
                    ),
            )
            .child(
                GlassCard::new(p)
                    .title("Markdown & Inline Tools")
                    .child(
                        GlassCheckbox::new("opt_md_hl", cfg.markdown_highlighting, p)
                            .label("Markdown Syntax Highlighting")
                            .subtitle("Highlight headings, code, checklists, quotes, and links")
                            .on_toggle({
                                let on_action = on_action.clone();
                                move |next, window, cx| {
                                    on_action(
                                        SettingsAction::ToggleMarkdownHighlight(next),
                                        window,
                                        cx,
                                    );
                                }
                            }),
                    )
                    .child(
                        GlassCheckbox::new("opt_inline_math", cfg.inline_math, p)
                            .label("Live Inline Math & Conversions")
                            .subtitle("Evaluate arithmetic, variables, percentages, and sum/avg inline")
                            .on_toggle({
                                let on_action = on_action.clone();
                                move |next, window, cx| {
                                    on_action(SettingsAction::ToggleInlineMath(next), window, cx);
                                }
                            }),
                    ),
            )
            .child(
                GlassCard::new(p)
                    .title("Notes Storage (.md Files)")
                    .child(
                        div()
                            .pb(px(4.0))
                            .font(ui_font(false))
                            .text_size(px(12.0))
                            .text_color(p.secondary_text)
                            .child("Notes Folder"),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_1().min_w(px(120.0)).child(notes_dir_input.clone()))
                            .child(
                                GlassButton::new("btn_apply_dir", "Apply", p).on_click({
                                    let on_action = on_action.clone();
                                    let inp = notes_dir_input.clone();
                                    move |_, window, cx| {
                                        let dir = inp.read(cx).text().trim().to_string();
                                        on_action(SettingsAction::ApplyNotesDir(dir), window, cx);
                                    }
                                }),
                            )
                            .child(
                                GlassButton::new("btn_open_dir", "Open", p).on_click(
                                    move |_, window, cx| {
                                        on_action(SettingsAction::OpenNotesFolder, window, cx);
                                    },
                                ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_appearance_tab(
        &self,
        p: gpui_glass_ui::GlassPalette,
        _cx: &gpui::Context<Self>,
    ) -> AnyElement {
        use gpui_glass_ui::GlassTintPreset;
        let cfg = &self.state.config;
        let on_action = self.on_action.clone();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                GlassCard::new(p)
                    .title("Glass Backdrop")
                    .child(
                        div()
                            .pb(px(4.0))
                            .font(ui_font(false))
                            .text_size(px(12.0))
                            .text_color(p.secondary_text)
                            .child("Glass Theme"),
                    )
                    .child(
                        GlassSegmentedControl::new(
                            "rn_glass_preset",
                            vec![
                                (GlassTintPreset::Dark, GlassTintPreset::Dark.label()),
                                (GlassTintPreset::Light, GlassTintPreset::Light.label()),
                                (GlassTintPreset::System, GlassTintPreset::System.label()),
                            ],
                            if cfg.glass_tint_color.is_none() {
                                Some(cfg.glass_tint_preset)
                            } else {
                                None
                            },
                            p,
                        )
                        .on_select({
                            let on_action = on_action.clone();
                            move |preset, window, cx| {
                                on_action(SettingsAction::SetTintPreset(preset), window, cx);
                            }
                        }),
                    )
                    .child(div().h(px(8.0)))
                    .child(
                        GlassSliderRow::new(
                            "slider_opacity",
                            "Glass Tint Opacity",
                            (cfg.glass_tint_opacity * 100.0).round(),
                            10.0,
                            100.0,
                            1.0,
                            "%",
                            p,
                        )
                        .on_change({
                            let on_action = on_action.clone();
                            move |pct, window, cx| {
                                on_action(SettingsAction::SetTintOpacity(pct / 100.0), window, cx);
                            }
                        }),
                    )
                    .child(div().h(px(8.0)))
                    .child(
                        div()
                            .pb(px(4.0))
                            .font(ui_font(false))
                            .text_size(px(12.0))
                            .text_color(p.secondary_text)
                            .child("Background Texture"),
                    )
                    .child(
                        GlassSegmentedControl::new(
                            "rn_bg_pattern",
                            vec![
                                (
                                    GlassBackgroundPattern::None,
                                    GlassBackgroundPattern::None.label(),
                                ),
                                (
                                    GlassBackgroundPattern::Dotted,
                                    GlassBackgroundPattern::Dotted.label(),
                                ),
                                (
                                    GlassBackgroundPattern::Squared,
                                    GlassBackgroundPattern::Squared.label(),
                                ),
                            ],
                            Some(cfg.background_pattern),
                            p,
                        )
                        .on_select({
                            let on_action = on_action.clone();
                            move |pattern, window, cx| {
                                on_action(SettingsAction::SetBackgroundPattern(pattern), window, cx);
                            }
                        }),
                    )
                    .when(cfg.background_pattern != GlassBackgroundPattern::None, |el| {
                        let opacity_label = match cfg.background_pattern {
                            GlassBackgroundPattern::Dotted => "Dot Opacity",
                            _ => "Grid Opacity",
                        };
                        el.child(div().h(px(6.0)))
                            .child(
                                GlassSliderRow::new(
                                    "slider_pattern_opacity",
                                    opacity_label,
                                    (cfg.background_pattern_opacity * 100.0).round(),
                                    5.0,
                                    100.0,
                                    1.0,
                                    "%",
                                    p,
                                )
                                .on_change({
                                    let on_action = on_action.clone();
                                    move |pct, window, cx| {
                                        on_action(
                                            SettingsAction::SetBackgroundPatternOpacity(pct / 100.0),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            )
                            .child(div().h(px(4.0)))
                            .child(
                                GlassSliderRow::new(
                                    "slider_pattern_grid_size",
                                    "Grid Size",
                                    cfg.background_pattern_grid_size.round(),
                                    MIN_GLASS_PATTERN_GRID_SIZE,
                                    MAX_GLASS_PATTERN_GRID_SIZE,
                                    1.0,
                                    " px",
                                    p,
                                )
                                .on_change({
                                    let on_action = on_action.clone();
                                    move |sz, window, cx| {
                                        on_action(
                                            SettingsAction::SetBackgroundPatternGridSize(sz),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            )
                    })
                    .child(div().h(px(10.0)))
                    .child({
                        let picker = GlassColorPicker::new(
                            "rn_tint_color_picker",
                            self.state.glass_style.tint_rgb(),
                            p,
                        )
                        .label("Background Tint Color")
                        .subtitle(if cfg.glass_tint_color.is_some() {
                            "Custom tint color active"
                        } else {
                            "Using theme preset color"
                        })
                        .hex_input(self.tint_hex_input.clone())
                        .on_change({
                            let on_action = on_action.clone();
                            move |rgb, window, cx| {
                                on_action(SettingsAction::SetTintColor(Some(rgb)), window, cx);
                            }
                        });
                        if cfg.glass_tint_color.is_some() {
                            let on_action = on_action.clone();
                            picker.on_reset("Reset", move |window, cx| {
                                on_action(SettingsAction::SetTintColor(None), window, cx);
                            })
                        } else {
                            picker
                        }
                    })
                    .child(div().h(px(6.0)))
                    .child(
                        GlassToggleRow::new(
                            "rn_always_show_chrome",
                            "Always Show Top & Bottom Bars",
                            cfg.always_show_chrome,
                            p,
                        )
                        .subtitle("Keep toolbars visible instead of revealing on hover")
                        .on_toggle({
                            let on_action = on_action.clone();
                            move |next, window, cx| {
                                on_action(SettingsAction::ToggleAlwaysShowChrome(next), window, cx);
                            }
                        }),
                    ),
            )
            .child(
                GlassCard::new(p)
                    .title("Window Geometry")
                    .child(
                        GlassSliderRow::new(
                            "slider_win_w",
                            "Window Width",
                            cfg.window_size[0],
                            360.0,
                            1200.0,
                            10.0,
                            " px",
                            p,
                        )
                        .on_change({
                            let on_action = on_action.clone();
                            move |w, window, cx| {
                                on_action(SettingsAction::SetWindowWidth(w), window, cx);
                            }
                        }),
                    )
                    .child(div().h(px(4.0)))
                    .child(
                        GlassSliderRow::new(
                            "slider_win_h",
                            "Window Height",
                            cfg.window_size[1],
                            280.0,
                            900.0,
                            10.0,
                            " px",
                            p,
                        )
                        .on_change({
                            let on_action = on_action.clone();
                            move |h, window, cx| {
                                on_action(SettingsAction::SetWindowHeight(h), window, cx);
                            }
                        }),
                    )
                    .child(div().h(px(6.0)))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font(ui_font(false))
                                    .text_size(px(11.5))
                                    .text_color(p.muted_text)
                                    .child("Move window back to primary screen center"),
                            )
                            .child(
                                GlassButton::new("btn_center_win", "Center Window", p).on_click(
                                    move |_, window, cx| {
                                        on_action(SettingsAction::CenterWindow, window, cx);
                                    },
                                ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_keybinds_tab(
        &self,
        p: gpui_glass_ui::GlassPalette,
        cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let cfg = &self.state.config;
        let entity = cx.entity().clone();
        let on_action = self.on_action.clone();
        let is_rec_global = self.state.recording_target == Some(RecordingTarget::GlobalToggle);

        let global_row = GlassKeybindRow::new(
            "kb_global_toggle",
            p,
            "Summon / Hide Rapid Notes (Global)",
            self.global_hotkey_input.clone(),
            cfg.keybinds.global_toggle_app.clone(),
            is_rec_global,
            "Win+Shift+A",
        )
        .subtitle("System-wide; recording distinguishes Left/Right modifiers (LShift, RShift, ...)")
        .on_action({
            let entity = entity.clone();
            move |act, window, cx| match act {
                KeybindRowAction::Apply(val) => {
                    entity.update(cx, |v, cx| {
                        v.state.recording_target = None;
                        v.emit(SettingsAction::RecordingChanged(None), window, cx);
                        v.emit(SettingsAction::ApplyGlobalHotkey(val), window, cx);
                        cx.notify();
                    });
                }
                KeybindRowAction::ToggleRecord => {
                    entity.update(cx, |v, cx| {
                        let next = if is_rec_global {
                            None
                        } else {
                            Some(RecordingTarget::GlobalToggle)
                        };
                        v.state.recording_target = next;
                        v.emit(SettingsAction::RecordingChanged(next), window, cx);
                        cx.notify();
                    });
                }
                KeybindRowAction::Reset => {
                    entity.update(cx, |v, cx| {
                        v.state.recording_target = None;
                        v.global_hotkey_input
                            .update(cx, |i, cx| i.set_text("Win+Shift+A", cx));
                        v.emit(SettingsAction::RecordingChanged(None), window, cx);
                        v.emit(
                            SettingsAction::ApplyGlobalHotkey("Win+Shift+A".to_string()),
                            window,
                            cx,
                        );
                        cx.notify();
                    });
                }
            }
        });

        let in_app_rows = KeybindSlot::ALL_IN_APP.into_iter().map(|slot| {
            let is_rec = self.state.recording_target == Some(RecordingTarget::InApp(slot));
            let input = self.in_app_keybind_inputs[&slot].clone();
            let entity = entity.clone();
            GlassKeybindRow::new(
                SharedString::from(format!("kb_slot_{slot:?}")),
                p,
                slot.label(),
                input.clone(),
                cfg.keybinds.get(slot).to_string(),
                is_rec,
                slot.default_shortcut(),
            )
            .on_action(move |act, window, cx| match act {
                KeybindRowAction::Apply(val) => {
                    entity.update(cx, |v, cx| {
                        v.state.recording_target = None;
                        v.emit(SettingsAction::RecordingChanged(None), window, cx);
                        v.emit(SettingsAction::ApplyInAppKeybind(slot, val), window, cx);
                        cx.notify();
                    });
                }
                KeybindRowAction::ToggleRecord => {
                    entity.update(cx, |v, cx| {
                        let next = if is_rec {
                            None
                        } else {
                            Some(RecordingTarget::InApp(slot))
                        };
                        v.state.recording_target = next;
                        v.emit(SettingsAction::RecordingChanged(next), window, cx);
                        cx.notify();
                    });
                }
                KeybindRowAction::Reset => {
                    let def = slot.default_shortcut().to_string();
                    entity.update(cx, |v, cx| {
                        v.state.recording_target = None;
                        input.update(cx, |i, cx| i.set_text(def.clone(), cx));
                        v.emit(SettingsAction::RecordingChanged(None), window, cx);
                        v.emit(SettingsAction::ApplyInAppKeybind(slot, def), window, cx);
                        cx.notify();
                    });
                }
            })
        });

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                GlassCard::new(p)
                    .title("Global Summon & Scroll Switching")
                    .child(global_row)
                    .when_some(self.state.global_hotkey_feedback.clone(), |el, (msg, ok)| {
                        let dot = if ok { p.success_text } else { p.danger_text };
                        el.child(div().h(px(4.0)))
                            .child(GlassStatusPill::new(p, dot, msg))
                    })
                    .child(div().h(px(8.0)))
                    .child(
                        div()
                            .pb(px(4.0))
                            .font(ui_font(false))
                            .text_size(px(12.0))
                            .text_color(p.secondary_text)
                            .child("Horizontal Scroll-Switch Modifier (+ Mouse Wheel)"),
                    )
                    .child(
                        GlassSegmentedControl::new(
                            "kb_scroll_mod",
                            vec![
                                (ScrollModifier::Alt, ScrollModifier::Alt.label()),
                                (ScrollModifier::Ctrl, ScrollModifier::Ctrl.label()),
                                (ScrollModifier::Shift, ScrollModifier::Shift.label()),
                                (ScrollModifier::CtrlAlt, ScrollModifier::CtrlAlt.label()),
                            ],
                            Some(cfg.keybinds.scroll_switch_modifier),
                            p,
                        )
                        .on_select({
                            let on_action = on_action.clone();
                            move |m, window, cx| {
                                on_action(SettingsAction::SetScrollModifier(m), window, cx);
                            }
                        }),
                    ),
            )
            .child(
                GlassCard::new(p)
                    .title("In-App Shortcuts")
                    .when_some(self.state.in_app_keybind_feedback.clone(), |el, (msg, ok)| {
                        let dot = if ok { p.success_text } else { p.danger_text };
                        el.child(GlassStatusPill::new(p, dot, msg))
                            .child(div().h(px(6.0)))
                    })
                    .child(div().flex().flex_col().gap(px(8.0)).children(in_app_rows))
                    .child(div().h(px(8.0)))
                    .child(
                        div().w_full().flex().justify_end().child(
                            GlassButton::new("btn_reset_all_kb", "Reset All Keybinds", p).on_click(
                                {
                                    let entity = entity.clone();
                                    let on_action = on_action.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |v, cx| {
                                            v.state.recording_target = None;
                                            cx.notify();
                                        });
                                        on_action(SettingsAction::ResetAllKeybinds, window, cx);
                                    }
                                },
                            ),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_system_tab(
        &self,
        p: gpui_glass_ui::GlassPalette,
        _cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let cfg = &self.state.config;
        let on_action = self.on_action.clone();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                GlassCard::new(p)
                    .title("Window & Tray Behavior")
                    .child(
                        div()
                            .font(ui_font(false))
                            .text_size(px(12.5))
                            .text_color(p.primary_text)
                            .child("Open App On"),
                    )
                    .child(
                        div()
                            .pb(px(4.0))
                            .font(ui_font(false))
                            .text_size(px(10.5))
                            .text_color(p.muted_text)
                            .child("Choose which monitor centers Rapid Notes when summoned"),
                    )
                    .child(
                        GlassSegmentedControl::new(
                            "rn_sys_open_mon",
                            vec![
                                (OpenMonitor::MainMonitor, OpenMonitor::MainMonitor.label()),
                                (OpenMonitor::MouseMonitor, OpenMonitor::MouseMonitor.label()),
                            ],
                            Some(cfg.open_monitor),
                            p,
                        )
                        .on_select({
                            let on_action = on_action.clone();
                            move |mon, window, cx| {
                                on_action(SettingsAction::SetOpenMonitor(mon), window, cx);
                            }
                        }),
                    )
                    .child(div().h(px(6.0)))
                    .child(
                        GlassToggleRow::new(
                            "rn_sys_start_hidden",
                            "Start Hidden in System Tray",
                            cfg.start_hidden,
                            p,
                        )
                        .subtitle("Launch quietly in the tray until summoned with your global hotkey")
                        .on_toggle({
                            let on_action = on_action.clone();
                            move |next, window, cx| {
                                on_action(SettingsAction::ToggleStartHidden(next), window, cx);
                            }
                        }),
                    )
                    .child(
                        GlassToggleRow::new(
                            "rn_sys_hide_blur",
                            "Hide When Window Loses Focus",
                            cfg.hide_on_focus_loss,
                            p,
                        )
                        .subtitle("Hide to background tray when clicking elsewhere (paused while pinned on top)")
                        .on_toggle({
                            let on_action = on_action.clone();
                            move |next, window, cx| {
                                on_action(SettingsAction::ToggleHideOnFocusLoss(next), window, cx);
                            }
                        }),
                    )
                    .child(
                        GlassToggleRow::new(
                            "rn_sys_auto_del",
                            "Auto-Delete Empty Notes on Switch",
                            cfg.auto_delete_empty,
                            p,
                        )
                        .subtitle("Clean up blank scratchpad notes when switching away")
                        .on_toggle({
                            let on_action = on_action.clone();
                            move |next, window, cx| {
                                on_action(SettingsAction::ToggleAutoDeleteEmpty(next), window, cx);
                            }
                        }),
                    ),
            )
            .into_any_element()
    }
}
