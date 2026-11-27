#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod editor;
mod keybinds;
mod markdown;
mod math;
mod notes;
mod settings_view;
mod tray;

use config::{AppConfig, OpenMonitor};
use editor::MarkdownEditor;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, BoxShadow, ClipboardItem, Context, CursorStyle,
    Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Point, QuitMode, Render,
    RenderImage, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    StyledText, WeakEntity, Window, WindowControlArea, WindowHandle, canvas, div, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_glass_ui::{
    capture_blurred_work_area_image, configure_tray_only_window, editor_font, extract_hwnd,
    flush_dwm, focus_window, get_cursor_monitor_work_area_px, get_foreground_hwnd,
    get_monitor_work_area_for_hwnd, get_primary_monitor_work_area_px, get_window_pos_px,
    glass_background_pattern_layer, glass_surface_container, glass_window_options, hide_window,
    is_pos_on_any_monitor, is_window_foreground, is_windows_light_theme,
    position_window_px_no_activate, prepare_window_cloaked_at_px, register_glass_fonts,
    resize_window_px, resolve_window_pos_in_work_area, rgba_u8, set_window_always_on_top,
    set_window_cloaked, set_window_pos_px_checked, show_window_at_px, show_window_to_front,
    trim_process_working_set, ui_font, unregister_raw_keyboard_input, wake_cloaked_window,
    with_alpha, BackgroundMode, GlassBackgroundPattern, GlassButton, GlassCard, GlassIcon,
    GlassIconButton, GlassIconKind, GlassPaginationDots, GlassStyle, GlassTextInput,
    GlassTintPreset, GlassToastPill, GlassWindowBackdrop,
};
use keybinds::{
    match_in_app_action, normalize_shortcut, GlobalHotkeyController, InAppAction,
    ScrollNoteSwitcher, SharedWakeState,
};
use markdown::{build_markdown_lines, StyledMarkdownLine};
use notes::{format_relative_time, word_and_char_count, NoteStore};
use settings_view::{
    RecordingTarget, SettingsAction, SettingsSharedState, SettingsTab, SettingsWindowView,
    OPTIONS_WINDOW_HEIGHT, OPTIONS_WINDOW_TITLE, OPTIONS_WINDOW_WIDTH,
};
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};
use tray::{TrayAction, TrayController};

const APP_WINDOW_TITLE: &str = "Rapid Notes (GPUI)";
const TOP_BAR_HEIGHT: f32 = 44.0;
const BOTTOM_BAR_HEIGHT: f32 = 42.0;
const TOP_BAR_BUTTON_SIZE: f32 = 32.0;
const BOTTOM_BAR_BUTTON_SIZE: f32 = 30.0;
const GRID_OUTER_PAD: f32 = 32.0;
const GRID_CARD_GAP: f32 = 24.0;
const GRID_FLYOUT_OPEN_SECS: f32 = 0.24;
const GRID_FLYOUT_CLOSE_SECS: f32 = 0.24;
const GRID_FLYOUT_STAGGER_SECS: f32 = 0.018;
const GRID_FLYOUT_MAX_STAGGER_SECS: f32 = 0.072;
const SLIDE_ANIM_SECS: f32 = 0.16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Editor,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GridAnimPhase {
    PendingOpen,
    Opening { started_at: Instant },
    Idle,
    Closing {
        started_at: Instant,
        focus_editor: bool,
        anchor_card_idx: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct GridLayout {
    card_w: f32,
    card_h: f32,
    cols: usize,
    rows: usize,
    start_x: f32,
    start_y: f32,
    content_h: f32,
    max_scroll_y: f32,
}

impl GridLayout {
    fn compute(viewport_w: f32, viewport_h: f32, editor_size: [f32; 2], total_cards: usize) -> Self {
        let total = total_cards.max(1);
        let card_w = editor_size[0].min((viewport_w - GRID_OUTER_PAD * 2.0).max(240.0));
        let card_h = editor_size[1].min((viewport_h - GRID_OUTER_PAD * 2.0).max(200.0));
        let avail_w = (viewport_w - GRID_OUTER_PAD * 2.0).max(card_w);
        let max_cols =
            ((avail_w + GRID_CARD_GAP) / (card_w + GRID_CARD_GAP)).floor().max(1.0) as usize;
        let cols = max_cols.min(total);
        let rows = total.div_ceil(cols);
        let grid_w = cols as f32 * card_w + cols.saturating_sub(1) as f32 * GRID_CARD_GAP;
        let grid_h = rows as f32 * card_h + rows.saturating_sub(1) as f32 * GRID_CARD_GAP;
        let start_x = ((viewport_w - grid_w) * 0.5).max(GRID_OUTER_PAD);
        let content_h = grid_h + GRID_OUTER_PAD * 2.0;
        let max_scroll_y = (content_h - viewport_h).max(0.0);
        let start_y = if max_scroll_y <= 0.0 {
            (viewport_h - grid_h) * 0.5
        } else {
            GRID_OUTER_PAD
        };

        Self {
            card_w,
            card_h,
            cols,
            rows,
            start_x,
            start_y,
            content_h,
            max_scroll_y,
        }
    }

    fn card_target_pos(&self, idx: usize) -> [f32; 2] {
        let r = idx / self.cols;
        let c = idx % self.cols;
        [
            self.start_x + c as f32 * (self.card_w + GRID_CARD_GAP),
            self.start_y + r as f32 * (self.card_h + GRID_CARD_GAP),
        ]
    }

    fn initial_scroll_y_for(&self, active_idx: usize, viewport_h: f32) -> f32 {
        if self.max_scroll_y <= 0.0 {
            return 0.0;
        }
        let center_y = self.card_target_pos(active_idx)[1] + self.card_h * 0.5;
        (center_y - viewport_h * 0.5).clamp(0.0, self.max_scroll_y)
    }

    fn scroll_y_to_reveal(&self, idx: usize, current_scroll_y: f32, viewport_h: f32) -> f32 {
        if self.max_scroll_y <= 0.0 {
            return 0.0;
        }
        let card_top = self.card_target_pos(idx)[1];
        let card_bottom = card_top + self.card_h;
        let view_top = current_scroll_y + GRID_OUTER_PAD;
        let view_bottom = current_scroll_y + viewport_h - GRID_OUTER_PAD;
        let next = if card_top < view_top {
            card_top - GRID_OUTER_PAD
        } else if card_bottom > view_bottom {
            card_bottom - viewport_h + GRID_OUTER_PAD
        } else {
            current_scroll_y
        };
        next.clamp(0.0, self.max_scroll_y)
    }
}

fn compute_grid_card_motion(
    phase: GridAnimPhase,
    elapsed_secs: f32,
    idx: usize,
    anchor_idx: usize,
    origin: [f32; 2],
    target: [f32; 2],
) -> ([f32; 2], f32) {
    match phase {
        GridAnimPhase::PendingOpen => {
            let alpha = if idx == anchor_idx { 1.0 } else { 0.0 };
            (origin, alpha)
        }
        GridAnimPhase::Opening { .. } => {
            let dist = idx.abs_diff(anchor_idx);
            let delay = if idx == anchor_idx {
                0.0
            } else {
                (dist as f32 * GRID_FLYOUT_STAGGER_SECS).min(GRID_FLYOUT_MAX_STAGGER_SECS)
            };
            let t = ((elapsed_secs - delay) / GRID_FLYOUT_OPEN_SECS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let pos = [
                origin[0] + (target[0] - origin[0]) * eased,
                origin[1] + (target[1] - origin[1]) * eased,
            ];
            let alpha = if idx == anchor_idx {
                1.0
            } else {
                (t * 1.45).clamp(0.0, 1.0)
            };
            (pos, alpha)
        }
        GridAnimPhase::Idle => (target, 1.0),
        GridAnimPhase::Closing { anchor_card_idx, .. } => {
            let total_span = GRID_FLYOUT_OPEN_SECS + GRID_FLYOUT_MAX_STAGGER_SECS;
            let close_span = (GRID_FLYOUT_CLOSE_SECS + GRID_FLYOUT_MAX_STAGGER_SECS).max(0.001);
            let reverse_elapsed =
                (total_span - elapsed_secs * (total_span / close_span)).clamp(0.0, total_span);
            let dist = idx.abs_diff(anchor_card_idx);
            let delay = if idx == anchor_card_idx {
                0.0
            } else {
                (dist as f32 * GRID_FLYOUT_STAGGER_SECS).min(GRID_FLYOUT_MAX_STAGGER_SECS)
            };
            let t = ((reverse_elapsed - delay) / GRID_FLYOUT_OPEN_SECS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let pos = [
                origin[0] + (target[0] - origin[0]) * eased,
                origin[1] + (target[1] - origin[1]) * eased,
            ];
            let alpha = if idx == anchor_card_idx {
                1.0
            } else {
                (t * 1.45).clamp(0.0, 1.0)
            };
            (pos, alpha)
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct GridPreviewCacheKey {
    notes_version: u64,
    font_family: String,
    font_size_bits: u32,
    markdown_highlighting: bool,
    is_light: bool,
    max_lines: usize,
}

struct CachedGridNotePreview {
    is_empty: bool,
    words: usize,
    chars: usize,
    lines: Vec<(SharedString, StyledMarkdownLine)>,
}

async fn race_wake_or_timer<F1: Future, F2: Future>(f1: F1, f2: F2) {
    let mut f1 = pin!(f1);
    let mut f2 = pin!(f2);
    std::future::poll_fn(|cx| {
        if f1.as_mut().poll(cx).is_ready() || f2.as_mut().poll(cx).is_ready() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

fn main() {
    let config = AppConfig::load();
    let notes = NoteStore::load(
        config.effective_notes_dir(),
        &config.note_order,
        config.active_note_file.as_deref(),
    );

    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            let resolved_font = register_glass_fonts(cx, &config.editor_font);
            let mut config = config;
            config.editor_font = resolved_font;

            let initial_size = size(px(config.window_size[0]), px(config.window_size[1]));
            let options = glass_window_options(APP_WINDOW_TITLE, initial_size, false);

            let _ = cx.open_window(options, |window, cx| {
                cx.new(|cx| RapidNotesApp::new(config, notes, window, cx))
            });
        });
}

struct RapidNotesApp {
    focus_handle: FocusHandle,
    config: AppConfig,
    notes: NoteStore,
    hwnd: Option<isize>,
    windows_is_light: bool,
    backdrop: GlassWindowBackdrop,
    last_applied_size: Option<([f32; 2], [i32; 2])>,
    startup_frames: u8,
    startup_hide_after_warmup: bool,

    // Visibility & OS integration
    wake_state: Arc<SharedWakeState>,
    hotkey_controller: GlobalHotkeyController,
    tray_controller: TrayController,
    window_hidden: bool,
    had_focus_since_show: bool,
    foreground_at_summon: Option<isize>,
    focus_retry_remaining: u8,
    shown_at: Instant,

    // Persistence tracking
    last_observed_pos_px: Option<[i32; 2]>,
    pos_dirty_since: Option<Instant>,
    notes_dirty_since: Option<Instant>,

    // View & Grid overlay state
    view_mode: ViewMode,
    grid_overlay_logical_size: Option<[f32; 2]>,
    saved_editor_pos_px: Option<[i32; 2]>,
    pending_cloak_rect_px: Option<([i32; 2], [i32; 2])>,
    uncloak_frames_remaining: u8,
    cloak_started_this_frame: bool,
    search_open: bool,
    search_input: Entity<GlassTextInput>,
    grid_selected_idx: usize,
    grid_origin_logical: [f32; 2],
    grid_scroll_y: f32,
    grid_anim_phase: GridAnimPhase,
    grid_hovered_idx: Option<usize>,
    grid_keyboard_nav: bool,
    grid_backdrop_image: Option<Arc<RenderImage>>,
    notes_version: u64,
    grid_preview_cache_key: Option<GridPreviewCacheKey>,
    grid_preview_cache: Vec<CachedGridNotePreview>,

    // Editor & animations
    editor: Entity<MarkdownEditor>,
    slide_started_at: Option<Instant>,
    slide_dir: f32,
    scroll_note_switcher: ScrollNoteSwitcher,
    nav_flash_until: Option<Instant>,
    toast: Option<(String, Instant)>,
    top_hovered: bool,
    bottom_hovered: bool,

    // Resize grip state
    resizing_drag: bool,
    resize_start_cursor: Point<gpui::Pixels>,
    resize_start_size: [f32; 2],

    // Secondary Settings window
    settings_window: Option<(
        WindowHandle<SettingsWindowView>,
        WeakEntity<SettingsWindowView>,
        Option<isize>,
    )>,
    active_settings_tab: SettingsTab,
    recording_target: Option<RecordingTarget>,
    global_hotkey_feedback: Option<(String, bool)>,
    in_app_keybind_feedback: Option<(String, bool)>,
}

impl RapidNotesApp {
    fn new(
        mut config: AppConfig,
        notes: NoteStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        config.note_order = notes.note_order();
        config.active_note_file = notes.active_filename();

        let hwnd = extract_hwnd(window);
        configure_tray_only_window(hwnd);
        let _ = unregister_raw_keyboard_input();
        let windows_is_light = is_windows_light_theme();

        let start_hidden = config.start_hidden && !config.always_on_top;

        let (wake_tx, wake_rx) = async_channel::unbounded::<()>();
        let wake_state = SharedWakeState::new();
        wake_state.set_wake_sender(wake_tx);
        wake_state.set_hwnd(hwnd);
        wake_state.set_always_on_top(config.always_on_top);
        wake_state.set_hidden(start_hidden);

        let hotkey_controller =
            GlobalHotkeyController::new(&config.keybinds.global_toggle_app, Arc::clone(&wake_state));
        let tray_controller = TrayController::new(config.always_on_top, Arc::clone(&wake_state));

        let editor_size = config.window_size;
        let ppp = window.scale_factor().max(1.0);
        let size_px = [
            (editor_size[0] * ppp).round() as i32,
            (editor_size[1] * ppp).round() as i32,
        ];
        let target_px = Self::compute_open_pos_px(&config, size_px);
        set_window_cloaked(hwnd, true);
        position_window_px_no_activate(hwnd, target_px, size_px);
        set_window_always_on_top(hwnd, config.always_on_top);
        config.window_pos = Some([target_px[0] as f32, target_px[1] as f32]);
        let _ = config.save();

        let global_hotkey_feedback = if let Some(ref err) = hotkey_controller.status_error {
            Some((err.clone(), false))
        } else {
            Some((
                format!(
                    "Global shortcut active: {}",
                    hotkey_controller.active_shortcut_str
                ),
                true,
            ))
        };

        let glass_style = GlassStyle::new(
            config.glass_tint_preset,
            config.glass_tint_opacity,
            windows_is_light,
        )
        .with_custom_tint_rgb(config.glass_tint_color)
        .with_pattern(config.background_pattern);
        let palette = glass_style.palette();

        let initial_content = notes
            .active_note()
            .map(|n| n.content.clone())
            .unwrap_or_default();

        let self_entity = cx.entity().clone();
        let editor = cx.new(|cx| {
            let entity_for_change = self_entity.clone();
            let entity_for_math = self_entity.clone();
            MarkdownEditor::new(
                initial_content,
                palette,
                config.editor_font.clone(),
                config.editor_font_size,
                config.markdown_highlighting,
                config.inline_math,
                config.keybinds.scroll_switch_modifier,
                move |new_text, _window, cx| {
                    entity_for_change.update(cx, |app, cx| {
                        if let Some(note) = app.notes.active_note_mut() {
                            note.content = new_text.to_string();
                            note.dirty = true;
                            app.notes_dirty_since = Some(Instant::now());
                            app.notes_version = app.notes_version.wrapping_add(1);
                            cx.notify();
                        }
                    });
                },
                move |copied_val, _window, cx| {
                    entity_for_math.update(cx, |app, cx| {
                        app.show_toast(format!("Copied {copied_val}"));
                        cx.notify();
                    });
                },
                cx,
            )
        });

        let search_input = cx.new(|cx| {
            let entity_for_search = self_entity.clone();
            GlassTextInput::new("Search notes...", "", palette, cx).on_change(
                move |_, _, cx| {
                    entity_for_search.update(cx, |_, cx| {
                        cx.notify();
                    });
                },
            )
        });

        let grid_selected_idx = notes.active_idx;
        let window_hidden = start_hidden;

        let mut app = Self {
            focus_handle: cx.focus_handle(),
            config,
            notes,
            hwnd,
            windows_is_light,
            backdrop: GlassWindowBackdrop::new(),
            last_applied_size: Some((editor_size, size_px)),
            startup_frames: 0,
            startup_hide_after_warmup: start_hidden,
            wake_state,
            hotkey_controller,
            tray_controller,
            window_hidden,
            had_focus_since_show: false,
            foreground_at_summon: None,
            focus_retry_remaining: 0,
            shown_at: Instant::now(),
            last_observed_pos_px: Some(target_px),
            pos_dirty_since: None,
            notes_dirty_since: None,
            view_mode: ViewMode::Editor,
            grid_overlay_logical_size: None,
            saved_editor_pos_px: None,
            pending_cloak_rect_px: None,
            uncloak_frames_remaining: 0,
            cloak_started_this_frame: false,
            search_open: false,
            search_input,
            grid_selected_idx,
            grid_origin_logical: [0.0, 0.0],
            grid_scroll_y: 0.0,
            grid_anim_phase: GridAnimPhase::Idle,
            grid_hovered_idx: None,
            grid_keyboard_nav: false,
            grid_backdrop_image: None,
            notes_version: 0,
            grid_preview_cache_key: None,
            grid_preview_cache: Vec::new(),
            editor: editor.clone(),
            slide_started_at: None,
            slide_dir: 0.0,
            scroll_note_switcher: ScrollNoteSwitcher::default(),
            nav_flash_until: None,
            toast: None,
            top_hovered: false,
            bottom_hovered: false,
            resizing_drag: false,
            resize_start_cursor: point(px(0.0), px(0.0)),
            resize_start_size: editor_size,
            settings_window: None,
            active_settings_tab: SettingsTab::default(),
            recording_target: None,
            global_hotkey_feedback,
            in_app_keybind_feedback: None,
        };

        app.ensure_dwm_synced();
        if start_hidden {
            wake_cloaked_window(hwnd);
        } else {
            let got_focus = prepare_window_cloaked_at_px(
                hwnd,
                target_px,
                size_px,
                app.config.always_on_top,
            );
            app.had_focus_since_show = got_focus;
            app.focus_retry_remaining = if got_focus { 0 } else { 3 };
            app.uncloak_frames_remaining = 2;
            app.backdrop.invalidate();
            app.ensure_dwm_synced();
            let ed_fh = editor.focus_handle(cx);
            window.focus(&ed_fh, cx);
        }

        // Background event-driven loop: sleeps with 0% CPU when hidden until woken by hotkey/tray,
        // and runs periodic focus/save/animation ticks only when active.
        let view = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| loop {
                let sleep_mode = view.update(cx, |app, _| {
                    if app.uncloak_frames_remaining > 0
                        || app.startup_frames < 5
                        || app.startup_hide_after_warmup
                    {
                        Some(Duration::from_millis(16))
                    } else if app.slide_started_at.is_some()
                        || app.is_grid_animating()
                        || app.focus_retry_remaining > 0
                        || app.toast.is_some()
                    {
                        Some(Duration::from_millis(16))
                    } else if !app.window_hidden
                        || app.notes_dirty_since.is_some()
                        || app.pos_dirty_since.is_some()
                        || app.nav_flash_until.is_some()
                        || app.settings_window.is_some()
                    {
                        Some(Duration::from_millis(120))
                    } else {
                        None
                    }
                });

                let Ok(mode) = sleep_mode else {
                    break;
                };

                match mode {
                    Some(dur) => {
                        race_wake_or_timer(wake_rx.recv(), cx.background_executor().timer(dur))
                            .await;
                    }
                    None => {
                        if wake_rx.recv().await.is_err() {
                            break;
                        }
                    }
                }
                while wake_rx.try_recv().is_ok() {}

                let keep_going = view.update_in(cx, |app, window, cx| {
                    app.tick(window, cx);
                });
                if keep_going.is_err() {
                    break;
                }
            })
            .detach();

        app
    }

    fn is_grid_animating(&self) -> bool {
        self.view_mode == ViewMode::Grid && !matches!(self.grid_anim_phase, GridAnimPhase::Idle)
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.wake_state.take_wake_pending();
        if self.handle_os_events(window, cx) {
            return;
        }

        let just_cloaked = std::mem::take(&mut self.cloak_started_this_frame);
        if self.uncloak_frames_remaining > 0 {
            if !just_cloaked {
                self.uncloak_frames_remaining -= 1;
            }
            if self.uncloak_frames_remaining == 1 {
                if let Some((pos, size_px)) = self.pending_cloak_rect_px.take() {
                    if !self.window_hidden {
                        position_window_px_no_activate(self.hwnd, pos, size_px);
                    }
                }
                self.ensure_dwm_synced();
                if !self.window_hidden && !is_window_foreground(self.hwnd) {
                    let _ = focus_window(self.hwnd);
                }
            } else if self.uncloak_frames_remaining == 0 && !self.window_hidden {
                if let Some((pos, size_px)) = self.pending_cloak_rect_px.take() {
                    position_window_px_no_activate(self.hwnd, pos, size_px);
                }
                self.ensure_dwm_synced();
                flush_dwm();
                set_window_cloaked(self.hwnd, false);
                if self.view_mode == ViewMode::Grid
                    && self.grid_anim_phase == GridAnimPhase::PendingOpen
                {
                    self.grid_anim_phase = GridAnimPhase::Opening {
                        started_at: Instant::now(),
                    };
                }
                if is_window_foreground(self.hwnd) {
                    self.had_focus_since_show = true;
                    self.focus_retry_remaining = 0;
                    self.foreground_at_summon = None;
                }
            }
        } else {
            self.ensure_window_size_synced(window);
        }

        if self.view_mode == ViewMode::Grid {
            match self.grid_anim_phase {
                GridAnimPhase::Opening { started_at }
                    if started_at.elapsed().as_secs_f32()
                        >= GRID_FLYOUT_OPEN_SECS + GRID_FLYOUT_MAX_STAGGER_SECS =>
                {
                    self.grid_anim_phase = GridAnimPhase::Idle;
                }
                GridAnimPhase::Closing {
                    started_at,
                    focus_editor,
                    ..
                } if started_at.elapsed().as_secs_f32()
                    >= GRID_FLYOUT_CLOSE_SECS + GRID_FLYOUT_MAX_STAGGER_SECS =>
                {
                    self.finish_exit_grid_mode(focus_editor, window, cx);
                }
                _ => {}
            }
        }

        if self.startup_frames < 5 {
            if self.startup_frames == 1 {
                self.backdrop.invalidate();
                self.ensure_dwm_synced();
            }
            self.startup_frames += 1;
            if self.startup_frames == 4 {
                if self.startup_hide_after_warmup {
                    self.startup_hide_after_warmup = false;
                    if self.window_hidden {
                        hide_window(self.hwnd);
                        set_window_cloaked(self.hwnd, false);
                    }
                }
                trim_process_working_set();
            }
        }

        self.track_persistence_and_focus(window, cx);
        if self.uncloak_frames_remaining > 0
            || self.startup_frames < 5
            || self.slide_started_at.is_some()
            || self.is_grid_animating()
            || self.toast.is_some()
            || self.nav_flash_until.is_some()
            || just_cloaked
        {
            cx.notify();
        }
    }

    fn compute_open_pos_px(config: &AppConfig, size_px: [i32; 2]) -> [i32; 2] {
        match config.open_monitor {
            OpenMonitor::MainMonitor => {
                let primary_work = get_primary_monitor_work_area_px();
                let saved_px = config
                    .window_pos
                    .map(|[x, y]| [x.round() as i32, y.round() as i32]);
                resolve_window_pos_in_work_area(saved_px, size_px, primary_work)
            }
            OpenMonitor::MouseMonitor => {
                let mouse_work = get_cursor_monitor_work_area_px();
                resolve_window_pos_in_work_area(None, size_px, mouse_work)
            }
        }
    }

    fn editor_logical_size(&self) -> [f32; 2] {
        self.config.window_size
    }

    fn desired_window_size(&self) -> [f32; 2] {
        match self.view_mode {
            ViewMode::Editor => self.editor_logical_size(),
            ViewMode::Grid => self
                .grid_overlay_logical_size
                .unwrap_or_else(|| self.editor_logical_size()),
        }
    }

    fn current_glass_style(&self) -> GlassStyle {
        GlassStyle::new(
            self.config.glass_tint_preset,
            self.config.glass_tint_opacity,
            self.windows_is_light,
        )
        .with_custom_tint_rgb(self.config.glass_tint_color)
        .with_pattern(self.config.background_pattern)
    }

    fn sync_child_styles(&mut self, cx: &mut Context<Self>) {
        let style = self.current_glass_style();
        let palette = style.palette();
        let font_family = self.config.editor_font.clone();
        let font_size = self.config.editor_font_size;
        let hl = self.config.markdown_highlighting;
        let math = self.config.inline_math;
        let scroll_mod = self.config.keybinds.scroll_switch_modifier;

        self.editor.update(cx, |ed, cx| {
            ed.update_style(palette, font_family, font_size, hl, math, scroll_mod, cx);
        });
        self.search_input.update(cx, |inp, cx| {
            inp.set_palette(palette, cx);
        });
    }

    fn ensure_dwm_synced(&mut self) {
        if self.config.glass_tint_preset == GlassTintPreset::System {
            self.windows_is_light = is_windows_light_theme();
        }
        let is_light = self.current_glass_style().is_light();
        let mode = match self.view_mode {
            ViewMode::Editor => BackgroundMode::FrostedGlass,
            ViewMode::Grid => BackgroundMode::Transparent,
        };
        self.backdrop.sync(self.hwnd, mode, is_light);
    }

    fn ensure_window_size_synced(&mut self, window: &mut Window) {
        let target = self.desired_window_size();
        let ppp = window.scale_factor().max(1.0);
        let target_px = [
            (target[0] * ppp).round() as i32,
            (target[1] * ppp).round() as i32,
        ];
        if self.last_applied_size != Some((target, target_px)) {
            window.resize(size(px(target[0]), px(target[1])));
            resize_window_px(self.hwnd, target_px[0], target_px[1]);
            self.last_applied_size = Some((target, target_px));
            self.backdrop.invalidate();
            self.ensure_dwm_synced();
        }
    }

    fn apply_viewport_geometry_cloaked(
        &mut self,
        window: &mut Window,
        logical_size: [f32; 2],
        pos_px: [i32; 2],
        size_px: [i32; 2],
    ) {
        set_window_cloaked(self.hwnd, true);
        self.pending_cloak_rect_px = Some((pos_px, size_px));
        self.uncloak_frames_remaining = 2;
        self.cloak_started_this_frame = true;
        window.resize(size(px(logical_size[0]), px(logical_size[1])));
        position_window_px_no_activate(self.hwnd, pos_px, size_px);
        self.last_applied_size = Some((logical_size, size_px));
        self.backdrop.invalidate();
        self.ensure_dwm_synced();
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn sync_config_note_metadata(&mut self) {
        self.config.note_order = self.notes.note_order();
        self.config.active_note_file = self.notes.active_filename();
    }

    fn flush_dirty_notes_and_config(&mut self) {
        self.notes.save_all_dirty();
        self.notes_dirty_since = None;
        self.sync_config_note_metadata();
        let _ = self.config.save();
    }

    fn clear_grid_backdrop_image(&mut self, window: &mut Window) {
        if let Some(img) = self.grid_backdrop_image.take() {
            let _ = window.drop_image(img);
        }
    }

    fn hide_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_dirty_notes_and_config();

        if self.view_mode == ViewMode::Grid {
            self.view_mode = ViewMode::Editor;
            self.grid_overlay_logical_size = None;
            self.grid_anim_phase = GridAnimPhase::Idle;
            self.grid_hovered_idx = None;
            self.grid_keyboard_nav = false;
            self.grid_scroll_y = 0.0;
            self.clear_grid_backdrop_image(window);
            self.search_open = false;
            self.search_input.update(cx, |i, cx| i.set_text("", cx));
            let editor_size = self.editor_logical_size();
            let ppp = window.scale_factor().max(1.0);
            let size_px = [
                (editor_size[0] * ppp).round() as i32,
                (editor_size[1] * ppp).round() as i32,
            ];
            let restore_px = self
                .saved_editor_pos_px
                .take()
                .unwrap_or_else(|| Self::compute_open_pos_px(&self.config, size_px));
            window.resize(size(px(editor_size[0]), px(editor_size[1])));
            position_window_px_no_activate(self.hwnd, restore_px, size_px);
            self.last_applied_size = Some((editor_size, size_px));
            self.last_observed_pos_px = Some(restore_px);
            self.backdrop.invalidate();
            self.ensure_dwm_synced();
        }

        self.startup_hide_after_warmup = false;
        self.uncloak_frames_remaining = 0;
        self.cloak_started_this_frame = false;
        self.pending_cloak_rect_px = None;
        self.window_hidden = true;
        self.had_focus_since_show = false;
        self.foreground_at_summon = None;
        self.focus_retry_remaining = 0;
        self.wake_state.set_hidden(true);
        hide_window(self.hwnd);
        set_window_cloaked(self.hwnd, false);
        cx.notify();
    }

    fn show_and_focus_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_hidden = self.window_hidden;
        if self.view_mode == ViewMode::Grid {
            self.view_mode = ViewMode::Editor;
            self.grid_overlay_logical_size = None;
            self.grid_anim_phase = GridAnimPhase::Idle;
            self.grid_hovered_idx = None;
            self.grid_keyboard_nav = false;
            self.grid_scroll_y = 0.0;
            self.clear_grid_backdrop_image(window);
            self.backdrop.invalidate();
        }
        self.startup_hide_after_warmup = false;
        self.window_hidden = false;
        self.shown_at = Instant::now();
        self.wake_state.set_hidden(false);

        let editor_size = self.editor_logical_size();
        let ppp = window.scale_factor().max(1.0);
        let size_px = [
            (editor_size[0] * ppp).round() as i32,
            (editor_size[1] * ppp).round() as i32,
        ];
        let pos_px = Self::compute_open_pos_px(&self.config, size_px);
        let size_changed = self.last_applied_size != Some((editor_size, size_px));
        self.last_observed_pos_px = Some(pos_px);
        self.last_applied_size = Some((editor_size, size_px));

        let prev_fg = get_foreground_hwnd().filter(|&fg| Some(fg) != self.hwnd);

        if size_changed {
            window.resize(size(px(editor_size[0]), px(editor_size[1])));
        }
        configure_tray_only_window(self.hwnd);

        if was_hidden {
            let got_focus =
                prepare_window_cloaked_at_px(self.hwnd, pos_px, size_px, self.config.always_on_top);
            self.had_focus_since_show = got_focus;
            self.foreground_at_summon = if got_focus { None } else { prev_fg };
            self.focus_retry_remaining = if got_focus { 0 } else { 3 };
            self.backdrop.invalidate();
            self.ensure_dwm_synced();
            self.pending_cloak_rect_px = None;
            self.uncloak_frames_remaining = 2;
            self.cloak_started_this_frame = true;
        } else {
            show_window_at_px(self.hwnd, pos_px, size_px, self.config.always_on_top);
            let got_focus = is_window_foreground(self.hwnd);
            self.had_focus_since_show = got_focus;
            self.foreground_at_summon = if got_focus { None } else { prev_fg };
            self.focus_retry_remaining = if got_focus { 0 } else { 3 };
            self.ensure_dwm_synced();
        }

        if self.view_mode == ViewMode::Editor {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        cx.notify();
    }

    fn toggle_visibility_from_summon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.window_hidden
            && is_window_foreground(self.hwnd)
            && self.shown_at.elapsed() >= Duration::from_millis(180)
        {
            if self.config.always_on_top {
                self.show_toast("Pinned on top — unpin to hide");
                cx.notify();
            } else {
                self.hide_to_tray(window, cx);
            }
        } else {
            self.show_and_focus_window(window, cx);
        }
    }

    fn enter_grid_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_mode == ViewMode::Grid {
            if matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. }) {
                self.grid_anim_phase = GridAnimPhase::Idle;
                cx.notify();
            }
            return;
        }
        self.notes.save_all_dirty();
        self.saved_editor_pos_px = get_window_pos_px(self.hwnd).or(self.last_observed_pos_px);
        let work_rect = get_monitor_work_area_for_hwnd(self.hwnd, self.saved_editor_pos_px);
        let ppp = window.scale_factor().max(1.0);

        set_window_cloaked(self.hwnd, true);
        flush_dwm();
        self.clear_grid_backdrop_image(window);
        self.grid_backdrop_image = capture_blurred_work_area_image(work_rect, cx.svg_renderer());

        let overlay_pos_px = [work_rect[0], work_rect[1]];
        let overlay_size_px = [
            (work_rect[2] - work_rect[0]).max(1),
            (work_rect[3] - work_rect[1]).max(1),
        ];
        let overlay_logical = [
            (overlay_size_px[0] as f32 / ppp).round().max(320.0),
            (overlay_size_px[1] as f32 / ppp).round().max(240.0),
        ];

        let editor_size = self.editor_logical_size();
        let layout = GridLayout::compute(
            overlay_logical[0],
            overlay_logical[1],
            editor_size,
            self.notes.notes.len() + 1,
        );

        let ed_size_px = [
            (editor_size[0] * ppp).round() as i32,
            (editor_size[1] * ppp).round() as i32,
        ];
        let editor_pos_px = self
            .saved_editor_pos_px
            .unwrap_or_else(|| resolve_window_pos_in_work_area(None, ed_size_px, work_rect));
        let origin_x = ((editor_pos_px[0] - work_rect[0]) as f32 / ppp)
            .clamp(0.0, (overlay_logical[0] - layout.card_w).max(0.0));
        let origin_y = ((editor_pos_px[1] - work_rect[1]) as f32 / ppp)
            .clamp(0.0, (overlay_logical[1] - layout.card_h).max(0.0));

        self.view_mode = ViewMode::Grid;
        self.grid_overlay_logical_size = Some(overlay_logical);
        self.grid_origin_logical = [origin_x, origin_y];
        self.grid_selected_idx = self.notes.active_idx;
        self.grid_hovered_idx = None;
        self.grid_keyboard_nav = false;
        self.grid_scroll_y = layout.initial_scroll_y_for(self.notes.active_idx, overlay_logical[1]);
        self.grid_anim_phase = GridAnimPhase::PendingOpen;
        self.search_open = false;
        self.search_input.update(cx, |i, cx| i.set_text("", cx));
        self.pos_dirty_since = None;

        self.apply_viewport_geometry_cloaked(
            window,
            overlay_logical,
            overlay_pos_px,
            overlay_size_px,
        );
        self.wake_state.wake();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn begin_exit_grid_mode(
        &mut self,
        focus_editor: bool,
        anchor_card_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Grid
            || matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. })
        {
            return;
        }
        if self.uncloak_frames_remaining > 0 {
            self.finish_exit_grid_mode(focus_editor, window, cx);
            return;
        }
        self.grid_anim_phase = GridAnimPhase::Closing {
            started_at: Instant::now(),
            focus_editor,
            anchor_card_idx,
        };
        self.wake_state.wake();
        cx.notify();
    }

    fn finish_exit_grid_mode(
        &mut self,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Grid {
            return;
        }

        let editor_size = self.editor_logical_size();
        let ppp = window.scale_factor().max(1.0);
        let size_px = [
            (editor_size[0] * ppp).round() as i32,
            (editor_size[1] * ppp).round() as i32,
        ];
        let restored_px = match self.saved_editor_pos_px.take() {
            Some([x, y]) if is_pos_on_any_monitor(x, y, size_px[0], size_px[1]) => [x, y],
            _ => Self::compute_open_pos_px(&self.config, size_px),
        };

        self.view_mode = ViewMode::Editor;
        self.grid_overlay_logical_size = None;
        self.grid_anim_phase = GridAnimPhase::Idle;
        self.grid_hovered_idx = None;
        self.grid_keyboard_nav = false;
        self.grid_scroll_y = 0.0;
        self.clear_grid_backdrop_image(window);
        self.search_open = false;
        self.search_input.update(cx, |i, cx| i.set_text("", cx));
        self.last_observed_pos_px = Some(restored_px);
        self.pos_dirty_since = None;

        self.apply_viewport_geometry_cloaked(window, editor_size, restored_px, size_px);
        if focus_editor {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        cx.notify();
    }

    fn set_always_on_top(&mut self, enabled: bool) {
        self.config.always_on_top = enabled;
        self.wake_state.set_always_on_top(enabled);
        set_window_always_on_top(self.hwnd, enabled);
        self.backdrop.invalidate();
        self.ensure_dwm_synced();
        self.tray_controller.sync_always_on_top(enabled);
        let _ = self.config.save();
    }

    fn center_window_on_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_mode == ViewMode::Grid {
            self.finish_exit_grid_mode(false, window, cx);
        }
        let size_l = self.editor_logical_size();
        let ppp = window.scale_factor().max(1.0);
        let size_px = [
            (size_l[0] * ppp).round() as i32,
            (size_l[1] * ppp).round() as i32,
        ];
        let work_rect = match self.config.open_monitor {
            OpenMonitor::MainMonitor => get_primary_monitor_work_area_px(),
            OpenMonitor::MouseMonitor => get_cursor_monitor_work_area_px(),
        };
        let centered = resolve_window_pos_in_work_area(None, size_px, work_rect);
        let actual_px = set_window_pos_px_checked(self.hwnd, Some(centered), size_px[0], size_px[1]);
        self.last_observed_pos_px = Some(actual_px);
        self.last_applied_size = None;
        self.backdrop.invalidate();
        self.config.window_pos = Some([actual_px[0] as f32, actual_px[1] as f32]);
        let _ = self.config.save();
        if !self.window_hidden {
            show_window_to_front(self.hwnd, self.config.always_on_top);
        }
        cx.notify();
    }

    fn open_notes_folder_in_explorer(&self) {
        let _ = std::fs::create_dir_all(&self.notes.notes_dir);
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("explorer.exe")
                .arg(&self.notes.notes_dir)
                .spawn();
        }
    }

    fn make_settings_shared_state(&self) -> SettingsSharedState {
        SettingsSharedState {
            config: self.config.clone(),
            active_notes_dir: self.notes.notes_dir.to_string_lossy().to_string(),
            glass_style: self.current_glass_style(),
            global_hotkey_feedback: self.global_hotkey_feedback.clone(),
            in_app_keybind_feedback: self.in_app_keybind_feedback.clone(),
            active_tab: self.active_settings_tab,
            recording_target: self.recording_target,
        }
    }

    fn sync_settings_window(&self, cx: &mut App) {
        if let Some((_, settings_entity, _)) = &self.settings_window {
            let settings_entity = settings_entity.clone();
            let shared = self.make_settings_shared_state();
            cx.defer(move |cx| {
                let _ = settings_entity.update(cx, |view, cx| {
                    view.sync_from_state(shared, cx);
                });
            });
        }
    }

    fn open_settings_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, _, opt_hwnd)) = &self.settings_window {
            if let Some(h) = *opt_hwnd {
                gpui_glass_ui::bring_hwnd_to_front(Some(h));
                return;
            }
        }

        let ppp = window.scale_factor().max(1.0);
        let work_rect = get_monitor_work_area_for_hwnd(self.hwnd, self.last_observed_pos_px);
        let work_h_logical = ((work_rect[3] - work_rect[1]) as f32 / ppp).max(400.0);
        let logical_h = OPTIONS_WINDOW_HEIGHT.min((work_h_logical - 32.0).max(400.0)).round();
        let size_px = [
            (OPTIONS_WINDOW_WIDTH * ppp).round() as i32,
            (logical_h * ppp).round() as i32,
        ];
        let saved_px = self
            .config
            .settings_window_pos
            .map(|[x, y]| [x.round() as i32, y.round() as i32]);
        let pos_px = resolve_window_pos_in_work_area(saved_px, size_px, work_rect);

        let shared = self.make_settings_shared_state();
        let is_light = shared.glass_style.is_light();
        let main_entity = cx.entity().clone();
        let main_window_handle = window.window_handle();

        let opts = glass_window_options(
            OPTIONS_WINDOW_TITLE,
            size(px(OPTIONS_WINDOW_WIDTH), px(logical_h)),
            false,
        );

        let mut created_hwnd = None;
        let mut created_entity = None;
        if let Ok(handle) = cx.open_window(opts, |win, cx| {
            let s_hwnd = extract_hwnd(win);
            created_hwnd = s_hwnd;
            configure_tray_only_window(s_hwnd);
            set_window_always_on_top(s_hwnd, true);
            gpui_glass_ui::sync_window_blur(s_hwnd, BackgroundMode::FrostedGlass, is_light);
            prepare_window_cloaked_at_px(s_hwnd, pos_px, size_px, true);
            flush_dwm();
            set_window_cloaked(s_hwnd, false);

            let main_entity = main_entity.clone();
            let main_win = main_window_handle;
            let view = cx.new(|cx| {
                SettingsWindowView::new(
                    shared,
                    s_hwnd,
                    move |action, _win, cx| {
                        let _ = main_win.update(cx, |_, main_window, cx| {
                            main_entity.update(cx, |app, cx| {
                                app.handle_settings_action(action, main_window, cx);
                            });
                        });
                    },
                    cx,
                )
            });
            created_entity = Some(view.downgrade());
            view
        }) {
            if let Some(settings_entity) = created_entity {
                self.settings_window = Some((handle, settings_entity, created_hwnd));
            }
        }
    }

    fn handle_settings_action(
        &mut self,
        action: SettingsAction,
        main_window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SettingsAction::FontChanged(font_name) => {
                let resolved = register_glass_fonts(cx, &font_name);
                self.config.editor_font = resolved;
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::FontSizeChanged(sz) => {
                self.config.editor_font_size = sz;
                self.config.clamp_values();
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::SetTintPreset(preset) => {
                self.config.glass_tint_preset = preset;
                self.config.glass_tint_color = None;
                self.ensure_dwm_synced();
                if let Some((_, _, s_hwnd)) = self.settings_window {
                    let is_light = self.current_glass_style().is_light();
                    gpui_glass_ui::sync_window_blur(s_hwnd, BackgroundMode::FrostedGlass, is_light);
                }
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::SetTintColor(color) => {
                let prev_is_light = self.current_glass_style().is_light();
                self.config.glass_tint_color = color;
                let _ = self.config.save();
                let next_is_light = self.current_glass_style().is_light();
                if prev_is_light != next_is_light {
                    self.ensure_dwm_synced();
                    if let Some((_, _, s_hwnd)) = self.settings_window {
                        gpui_glass_ui::sync_window_blur(
                            s_hwnd,
                            BackgroundMode::FrostedGlass,
                            next_is_light,
                        );
                    }
                    self.sync_child_styles(cx);
                }
            }
            SettingsAction::SetTintOpacity(op) => {
                self.config.glass_tint_opacity = op;
                self.config.clamp_values();
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::SetBackgroundPattern(pattern) => {
                self.config.background_pattern = pattern;
                let _ = self.config.save();
            }
            SettingsAction::SetWindowWidth(w) => {
                self.config.window_size[0] = w;
                self.config.clamp_values();
                if self.view_mode == ViewMode::Editor {
                    self.ensure_window_size_synced(main_window);
                }
                let _ = self.config.save();
            }
            SettingsAction::SetWindowHeight(h) => {
                self.config.window_size[1] = h;
                self.config.clamp_values();
                if self.view_mode == ViewMode::Editor {
                    self.ensure_window_size_synced(main_window);
                }
                let _ = self.config.save();
            }
            SettingsAction::CenterWindow => {
                self.center_window_on_screen(main_window, cx);
            }
            SettingsAction::ApplyNotesDir(path_str) => {
                let trimmed = path_str.trim();
                self.config.notes_dir = (!trimmed.is_empty()).then(|| trimmed.to_string());
                let new_dir = self.config.effective_notes_dir();
                self.notes.reload_dir(new_dir, &self.config.note_order);
                self.notes_version = self.notes_version.wrapping_add(1);
                let new_content = self
                    .notes
                    .active_note()
                    .map(|n| n.content.clone())
                    .unwrap_or_default();
                self.editor.update(cx, |ed, cx| ed.set_content(new_content, true, cx));
                self.sync_config_note_metadata();
                let _ = self.config.save();
            }
            SettingsAction::OpenNotesFolder => {
                self.open_notes_folder_in_explorer();
            }
            SettingsAction::ApplyGlobalHotkey(raw) => {
                match self.hotkey_controller.set_shortcut(&raw) {
                    Ok(()) => {
                        let norm = self.hotkey_controller.active_shortcut_str.clone();
                        self.config.keybinds.global_toggle_app = norm.clone();
                        self.global_hotkey_feedback =
                            Some((format!("Registered global shortcut: {norm}"), true));
                        let _ = self.config.save();
                    }
                    Err(err) => {
                        self.global_hotkey_feedback = Some((err, false));
                    }
                }
            }
            SettingsAction::ApplyInAppKeybind(slot, raw) => match normalize_shortcut(&raw) {
                Ok(norm) => {
                    self.config.keybinds.set(slot, norm.clone());
                    self.in_app_keybind_feedback =
                        Some((format!("Updated '{}': {norm}", slot.label()), true));
                    let _ = self.config.save();
                }
                Err(err) => {
                    self.in_app_keybind_feedback = Some((err, false));
                }
            },
            SettingsAction::ResetAllKeybinds => {
                self.config.keybinds.reset_all();
                let global_def = self.config.keybinds.global_toggle_app.clone();
                let _ = self.hotkey_controller.set_shortcut(&global_def);
                self.global_hotkey_feedback =
                    Some((format!("Reset all shortcuts (Global: {global_def})"), true));
                self.in_app_keybind_feedback = None;
                let _ = self.config.save();
            }
            SettingsAction::ToggleMarkdownHighlight(val) => {
                self.config.markdown_highlighting = val;
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::ToggleInlineMath(val) => {
                self.config.inline_math = val;
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::ToggleAlwaysShowChrome(val) => {
                self.config.always_show_chrome = val;
                let _ = self.config.save();
            }
            SettingsAction::SetScrollModifier(m) => {
                self.config.keybinds.scroll_switch_modifier = m;
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::SetOpenMonitor(mon) => {
                self.config.open_monitor = mon;
                let _ = self.config.save();
            }
            SettingsAction::ToggleStartHidden(val) => {
                self.config.start_hidden = val;
                let _ = self.config.save();
            }
            SettingsAction::ToggleHideOnFocusLoss(val) => {
                self.config.hide_on_focus_loss = val;
                let _ = self.config.save();
            }
            SettingsAction::ToggleAutoDeleteEmpty(val) => {
                self.config.auto_delete_empty = val;
                let _ = self.config.save();
            }
            SettingsAction::RecordingChanged(target) => {
                self.recording_target = target;
                let pause_global = target == Some(RecordingTarget::GlobalToggle);
                self.hotkey_controller.set_paused(pause_global);
            }
            SettingsAction::WindowClosed(pos_px) => {
                if let Some(p) = pos_px {
                    self.config.settings_window_pos = Some([p[0] as f32, p[1] as f32]);
                }
                self.settings_window = None;
                self.recording_target = None;
                self.hotkey_controller.set_paused(false);
                self.shown_at = Instant::now();
                self.had_focus_since_show = false;
                if !self.window_hidden {
                    show_window_to_front(self.hwnd, self.config.always_on_top);
                }
                let _ = self.config.save();
                cx.notify();
                return;
            }
        }

        self.sync_settings_window(cx);
        cx.notify();
    }

    fn create_and_focus_new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notes.create_note();
        self.notes_version = self.notes_version.wrapping_add(1);
        self.sync_config_note_metadata();
        let _ = self.config.save();
        self.grid_selected_idx = self.notes.active_idx;
        let text = self
            .notes
            .active_note()
            .map(|n| n.content.clone())
            .unwrap_or_default();

        if self.view_mode == ViewMode::Grid {
            self.editor.update(cx, |ed, cx| {
                ed.set_content(text, true, cx);
            });
            self.slide_started_at = None;
            self.show_toast("New note created");
            self.begin_exit_grid_mode(true, self.notes.active_idx, window, cx);
        } else {
            self.editor.update(cx, |ed, cx| {
                ed.set_content(text, true, cx);
                ed.focus(window, cx);
            });
            self.slide_dir = 1.0;
            self.slide_started_at = Some(Instant::now());
            self.nav_flash_until = Some(Instant::now() + Duration::from_millis(1400));
            self.show_toast("New note created");
            cx.notify();
        }
    }

    fn switch_to_note(
        &mut self,
        idx: usize,
        dir_hint: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.notes.switch_to(idx, self.config.auto_delete_empty) {
            self.notes_version = self.notes_version.wrapping_add(1);
            self.sync_config_note_metadata();
            let _ = self.config.save();
            self.grid_selected_idx = self.notes.active_idx;
            let text = self
                .notes
                .active_note()
                .map(|n| n.content.clone())
                .unwrap_or_default();
            let is_ed = self.view_mode == ViewMode::Editor;
            self.editor.update(cx, |ed, cx| {
                ed.set_content(text, true, cx);
                if is_ed {
                    ed.focus(window, cx);
                }
            });
            if is_ed {
                self.slide_dir = dir_hint;
                self.slide_started_at = Some(Instant::now());
                self.nav_flash_until = Some(Instant::now() + Duration::from_millis(1400));
            } else {
                self.slide_started_at = None;
            }
            cx.notify();
        }
    }

    fn step_note_horizontal(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev = self.notes.active_idx;
        if let Some(new_idx) = self.notes.step_note(delta, self.config.auto_delete_empty) {
            self.notes_version = self.notes_version.wrapping_add(1);
            self.sync_config_note_metadata();
            let _ = self.config.save();
            self.grid_selected_idx = new_idx;
            let text = self
                .notes
                .active_note()
                .map(|n| n.content.clone())
                .unwrap_or_default();
            let is_ed = self.view_mode == ViewMode::Editor;
            self.editor.update(cx, |ed, cx| {
                ed.set_content(text, true, cx);
                if is_ed {
                    ed.focus(window, cx);
                }
            });
            self.slide_dir = if new_idx > prev { 1.0 } else { -1.0 };
            self.slide_started_at = Some(Instant::now());
            self.nav_flash_until = Some(Instant::now() + Duration::from_millis(1400));
            cx.notify();
        } else {
            self.nav_flash_until = Some(Instant::now() + Duration::from_millis(900));
        }
    }

    fn delete_note_at(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.notes.delete_note(idx) {
            self.notes_version = self.notes_version.wrapping_add(1);
            self.sync_config_note_metadata();
            let _ = self.config.save();
            self.grid_selected_idx = self.notes.active_idx.min(self.notes.notes.len());
            let text = self
                .notes
                .active_note()
                .map(|n| n.content.clone())
                .unwrap_or_default();
            let is_ed = self.view_mode == ViewMode::Editor;
            self.editor.update(cx, |ed, cx| {
                ed.set_content(text, true, cx);
                if is_ed {
                    ed.focus(window, cx);
                }
            });
            self.show_toast("Note deleted");
            cx.notify();
        }
    }

    fn shutdown_and_close(&mut self, cx: &mut Context<Self>) {
        if self.view_mode == ViewMode::Editor {
            if let Some(pos_px) = get_window_pos_px(self.hwnd).or(self.last_observed_pos_px) {
                self.config.window_pos = Some([pos_px[0] as f32, pos_px[1] as f32]);
            }
        } else if let Some(pos_px) = self.saved_editor_pos_px {
            self.config.window_pos = Some([pos_px[0] as f32, pos_px[1] as f32]);
        }
        if let Some((handle, _, s_hwnd)) = self.settings_window.take() {
            if let Some(p) = get_window_pos_px(s_hwnd) {
                self.config.settings_window_pos = Some([p[0] as f32, p[1] as f32]);
            }
            let _ = handle.update(cx, |_, win, _| win.remove_window());
        }
        self.flush_dirty_notes_and_config();
        cx.quit();
    }

    fn handle_os_events(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.wake_state.is_quit_requested() {
            self.shutdown_and_close(cx);
            return true;
        }

        if self.hotkey_controller.poll_triggered() {
            self.toggle_visibility_from_summon(window, cx);
        }

        for action in self.tray_controller.poll_actions() {
            match action {
                TrayAction::ToggleWindow => {
                    self.toggle_visibility_from_summon(window, cx);
                }
                TrayAction::NewNote => {
                    self.show_and_focus_window(window, cx);
                    self.create_and_focus_new_note(window, cx);
                }
                TrayAction::OpenGrid => {
                    self.show_and_focus_window(window, cx);
                    self.enter_grid_mode(window, cx);
                }
                TrayAction::ToggleAlwaysOnTop => {
                    let next = !self.config.always_on_top;
                    self.set_always_on_top(next);
                    if next && self.window_hidden {
                        self.show_and_focus_window(window, cx);
                    }
                }
                TrayAction::OpenNotesFolder => {
                    self.open_notes_folder_in_explorer();
                }
                TrayAction::OpenSettings => {
                    self.show_and_focus_window(window, cx);
                    self.open_settings_window(window, cx);
                }
                TrayAction::Quit => {
                    self.shutdown_and_close(cx);
                    return true;
                }
            }
        }

        if self.window_hidden && !self.startup_hide_after_warmup {
            hide_window(self.hwnd);
            set_window_cloaked(self.hwnd, false);
        }

        false
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn should_hide_on_focus_loss(
        hide_on_focus_loss: bool,
        always_on_top: bool,
        is_focused: bool,
        had_focus_since_show: bool,
        shown_elapsed: Duration,
        startup_frames: u8,
        uncloak_frames_remaining: u8,
        resizing_drag: bool,
        settings_open: bool,
        self_hwnd: Option<isize>,
        foreground_at_summon: Option<isize>,
        current_foreground: Option<isize>,
    ) -> bool {
        if !hide_on_focus_loss
            || always_on_top
            || is_focused
            || startup_frames < 5
            || uncloak_frames_remaining > 0
            || resizing_drag
            || settings_open
        {
            return false;
        }

        if had_focus_since_show {
            return shown_elapsed >= Duration::from_millis(120);
        }

        shown_elapsed >= Duration::from_millis(800)
            && foreground_at_summon.is_some()
            && current_foreground
                .is_some_and(|fg| Some(fg) != self_hwnd && Some(fg) != foreground_at_summon)
    }

    fn track_persistence_and_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.window_hidden {
            let mut is_focused = if self.hwnd.is_some() {
                is_window_foreground(self.hwnd)
            } else {
                window.is_window_active()
            };

            if is_focused {
                self.had_focus_since_show = true;
                self.focus_retry_remaining = 0;
                self.foreground_at_summon = None;
            } else if self.focus_retry_remaining > 0
                && self.uncloak_frames_remaining == 0
                && self.shown_at.elapsed() >= Duration::from_millis(30)
            {
                self.focus_retry_remaining -= 1;
                show_window_to_front(self.hwnd, self.config.always_on_top);
                is_focused = if self.hwnd.is_some() {
                    is_window_foreground(self.hwnd)
                } else {
                    window.is_window_active()
                };
                if is_focused {
                    self.had_focus_since_show = true;
                    self.focus_retry_remaining = 0;
                    self.foreground_at_summon = None;
                }
            }

            if !is_focused
                && Self::should_hide_on_focus_loss(
                    self.config.hide_on_focus_loss,
                    self.config.always_on_top,
                    is_focused,
                    self.had_focus_since_show,
                    self.shown_at.elapsed(),
                    self.startup_frames,
                    self.uncloak_frames_remaining,
                    self.resizing_drag,
                    self.settings_window.is_some(),
                    self.hwnd,
                    self.foreground_at_summon,
                    get_foreground_hwnd(),
                )
            {
                self.hide_to_tray(window, cx);
                return;
            }
        }

        if !self.window_hidden && self.view_mode == ViewMode::Editor && self.uncloak_frames_remaining == 0 {
            if let Some(pos_px) = get_window_pos_px(self.hwnd) {
                let changed = match self.last_observed_pos_px {
                    Some(prev) => (prev[0] - pos_px[0]).abs() > 1 || (prev[1] - pos_px[1]).abs() > 1,
                    None => {
                        self.last_observed_pos_px = Some(pos_px);
                        false
                    }
                };
                if changed {
                    self.last_observed_pos_px = Some(pos_px);
                    self.pos_dirty_since = Some(Instant::now());
                }
            }
        }

        if let Some(dirty_at) = self.pos_dirty_since {
            if !self.resizing_drag && dirty_at.elapsed() >= Duration::from_millis(350) {
                if let Some(pos_px) = self.last_observed_pos_px {
                    self.config.window_pos = Some([pos_px[0] as f32, pos_px[1] as f32]);
                    let _ = self.config.save();
                }
                self.pos_dirty_since = None;
            }
        }

        if let Some(dirty_at) = self.notes_dirty_since {
            if dirty_at.elapsed() >= Duration::from_millis(450) {
                self.flush_dirty_notes_and_config();
            }
        }
    }

    fn execute_in_app_action(
        &mut self,
        action: InAppAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            InAppAction::ToggleGridView => match self.view_mode {
                ViewMode::Editor => self.enter_grid_mode(window, cx),
                ViewMode::Grid => {
                    self.begin_exit_grid_mode(true, self.notes.active_idx, window, cx)
                }
            },
            InAppAction::PrevNote => {
                if self.view_mode == ViewMode::Editor {
                    self.step_note_horizontal(-1, window, cx);
                }
            }
            InAppAction::NextNote => {
                if self.view_mode == ViewMode::Editor {
                    self.step_note_horizontal(1, window, cx);
                }
            }
            InAppAction::NewNote => self.create_and_focus_new_note(window, cx),
            InAppAction::DeleteNote => {
                if self.view_mode == ViewMode::Grid {
                    if self.grid_selected_idx < self.notes.notes.len() {
                        self.delete_note_at(self.grid_selected_idx, window, cx);
                    }
                } else {
                    self.delete_note_at(self.notes.active_idx, window, cx);
                }
            }
            InAppAction::OpenSettings => self.open_settings_window(window, cx),
            InAppAction::HideWindow => {
                if self.search_open {
                    self.search_open = false;
                    self.search_input.update(cx, |i, cx| i.set_text("", cx));
                    if self.view_mode == ViewMode::Editor {
                        self.editor.update(cx, |ed, cx| ed.focus(window, cx));
                    }
                } else if self.view_mode == ViewMode::Grid {
                    self.begin_exit_grid_mode(true, self.notes.active_idx, window, cx);
                } else if self.config.always_on_top {
                    self.show_toast("Pinned on top — unpin to hide");
                } else {
                    self.hide_to_tray(window, cx);
                }
            }
            InAppAction::ToggleAlwaysOnTop => {
                let next = !self.config.always_on_top;
                self.set_always_on_top(next);
                self.show_toast(if next {
                    "Pinned on top"
                } else {
                    "Unpinned from top"
                });
            }
            InAppAction::CopyNote => {
                let idx = if self.view_mode == ViewMode::Grid {
                    (self.grid_selected_idx < self.notes.notes.len())
                        .then_some(self.grid_selected_idx)
                } else {
                    Some(self.notes.active_idx)
                };
                if let Some(note) = idx.and_then(|i| self.notes.notes.get(i)) {
                    cx.write_to_clipboard(ClipboardItem::new_string(note.content.clone()));
                    self.show_toast("Copied note to clipboard");
                }
            }
            InAppAction::ToggleChecklist => {
                if self.view_mode == ViewMode::Editor {
                    self.editor
                        .update(cx, |ed, cx| ed.toggle_checklist_at_cursor(window, cx));
                }
            }
            InAppAction::SearchNotes => {
                if self.view_mode != ViewMode::Editor {
                    return;
                }
                self.search_open = !self.search_open;
                if self.search_open {
                    self.search_input.update(cx, |inp, cx| inp.focus(window, cx));
                } else {
                    self.search_input.update(cx, |i, cx| i.set_text("", cx));
                    self.editor.update(cx, |ed, cx| ed.focus(window, cx));
                }
            }
            InAppAction::FormatBold | InAppAction::FormatItalic | InAppAction::FormatCode => {
                if self.view_mode == ViewMode::Editor {
                    let delim = match action {
                        InAppAction::FormatBold => "**",
                        InAppAction::FormatItalic => "*",
                        _ => "`",
                    };
                    self.editor
                        .update(cx, |ed, cx| ed.wrap_selection(delim, window, cx));
                }
            }
        }
        cx.notify();
    }

    fn current_slide_offset(&mut self) -> f32 {
        let Some(started) = self.slide_started_at else {
            return 0.0;
        };
        let t = (started.elapsed().as_secs_f32() / SLIDE_ANIM_SECS).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.slide_started_at = None;
            return 0.0;
        }
        let eased = 1.0 - (1.0 - t).powi(3);
        self.slide_dir * 38.0 * (1.0 - eased)
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_hidden || self.recording_target.is_some() {
            return;
        }
        if let Some(action) = match_in_app_action(&event.keystroke, &self.config.keybinds) {
            self.execute_in_app_action(action, window, cx);
            cx.stop_propagation();
            return;
        }

        if self.view_mode == ViewMode::Grid {
            if matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. }) {
                return;
            }
            let total_cards = self.notes.notes.len() + 1;
            let win_size = window.viewport_size();
            let win_w = f32::from(win_size.width);
            let win_h = f32::from(win_size.height);
            let layout =
                GridLayout::compute(win_w, win_h, self.editor_logical_size(), total_cards);
            let cur = self.grid_selected_idx.min(total_cards - 1);
            let ks = &event.keystroke;
            if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.shift {
                let mut select_and_reveal = |next: usize| {
                    self.grid_selected_idx = next;
                    self.grid_keyboard_nav = true;
                    self.grid_scroll_y =
                        layout.scroll_y_to_reveal(next, self.grid_scroll_y, win_h);
                    cx.notify();
                    cx.stop_propagation();
                };
                match ks.key.as_str() {
                    "left" => select_and_reveal(cur.saturating_sub(1)),
                    "right" => select_and_reveal((cur + 1).min(total_cards - 1)),
                    "up" => select_and_reveal(cur.saturating_sub(layout.cols)),
                    "down" => select_and_reveal((cur + layout.cols).min(total_cards - 1)),
                    "home" => select_and_reveal(0),
                    "end" => select_and_reveal(total_cards - 1),
                    "pageup" => {
                        self.grid_scroll_y =
                            (self.grid_scroll_y - win_h * 0.8).clamp(0.0, layout.max_scroll_y);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "pagedown" => {
                        self.grid_scroll_y =
                            (self.grid_scroll_y + win_h * 0.8).clamp(0.0, layout.max_scroll_y);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "enter" => {
                        if cur >= self.notes.notes.len() {
                            self.create_and_focus_new_note(window, cx);
                        } else {
                            self.switch_to_note(cur, 0.0, window, cx);
                            self.begin_exit_grid_mode(true, self.notes.active_idx, window, cx);
                        }
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }
        }
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.window_hidden || self.recording_target.is_some() {
            self.scroll_note_switcher.reset();
            return;
        }
        if self.view_mode == ViewMode::Grid {
            let win_size = window.viewport_size();
            let layout = GridLayout::compute(
                f32::from(win_size.width),
                f32::from(win_size.height),
                self.editor_logical_size(),
                self.notes.notes.len() + 1,
            );
            let dy = match event.delta {
                ScrollDelta::Lines(p) => -p.y * 64.0,
                ScrollDelta::Pixels(p) => -f32::from(p.y),
            };
            if layout.max_scroll_y > 0.0 && dy.abs() > 0.001 {
                let next = (self.grid_scroll_y + dy).clamp(0.0, layout.max_scroll_y);
                if (next - self.grid_scroll_y).abs() > 0.01 {
                    self.grid_scroll_y = next;
                    cx.notify();
                }
            }
            cx.stop_propagation();
            return;
        }
        let (delta, is_lines) = match event.delta {
            ScrollDelta::Lines(p) => ((p.x, p.y), true),
            ScrollDelta::Pixels(p) => ((f32::from(p.x), f32::from(p.y)), false),
        };
        let (consumed, dir) = self.scroll_note_switcher.process_wheel(
            delta,
            is_lines,
            event.modifiers,
            self.config.keybinds.scroll_switch_modifier,
            Instant::now(),
        );
        if consumed {
            cx.stop_propagation();
            if dir != 0 {
                self.step_note_horizontal(dir as isize, window, cx);
            }
        }
    }
}

impl Focusable for RapidNotesApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RapidNotesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = self.current_glass_style();
        let palette = style.palette();

        let win_size = window.viewport_size();
        let win_w = f32::from(win_size.width);
        let win_h = f32::from(win_size.height);

        let toast_el = if let Some((ref msg, created_at)) = self.toast {
            let age = created_at.elapsed().as_secs_f32();
            if age < 1.8 {
                let fade = if age > 1.3 {
                    1.0 - ((age - 1.3) / 0.5).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let bottom_off = if self.view_mode == ViewMode::Grid {
                    18.0
                } else {
                    BOTTOM_BAR_HEIGHT + 6.0
                };
                Some(
                    div()
                        .absolute()
                        .bottom(px(bottom_off))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(GlassToastPill::new(palette, msg.clone(), fade)),
                )
            } else {
                self.toast = None;
                None
            }
        } else {
            None
        };

        if self.slide_started_at.is_some() || self.toast.is_some() || self.is_grid_animating() {
            window.request_animation_frame();
        }

        let body: AnyElement = match self.view_mode {
            ViewMode::Editor => self.render_editor_view(palette, window, cx),
            ViewMode::Grid => self.render_grid_view(&style, palette, win_w, win_h, window, cx),
        };

        let root = match self.view_mode {
            ViewMode::Editor => glass_surface_container(&style),
            ViewMode::Grid => div().relative().size_full().flex().flex_col().overflow_hidden(),
        };

        root.relative()
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if this.resizing_drag {
                    let dx = f32::from(ev.position.x - this.resize_start_cursor.x);
                    let dy = f32::from(ev.position.y - this.resize_start_cursor.y);
                    this.config.window_size[0] =
                        (this.resize_start_size[0] + dx).clamp(360.0, 1200.0).round();
                    this.config.window_size[1] =
                        (this.resize_start_size[1] + dy).clamp(280.0, 900.0).round();
                    this.ensure_window_size_synced(window);
                    cx.notify();
                } else if this.view_mode == ViewMode::Editor {
                    let h = f32::from(window.viewport_size().height);
                    let y = f32::from(ev.position.y);
                    let top_h = y <= TOP_BAR_HEIGHT + 4.0;
                    let bot_h = y >= h - BOTTOM_BAR_HEIGHT - 4.0;
                    if top_h != this.top_hovered || bot_h != this.bottom_hovered {
                        this.top_hovered = top_h;
                        this.bottom_hovered = bot_h;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.resizing_drag {
                        this.resizing_drag = false;
                        let _ = this.config.save();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    if this.resizing_drag {
                        this.resizing_drag = false;
                        let _ = this.config.save();
                    }
                }),
            )
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .child(body)
            .when_some(toast_el, |el, toast| el.child(toast))
    }
}

impl RapidNotesApp {
    fn render_editor_view(
        &mut self,
        p: gpui_glass_ui::GlassPalette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity().clone();
        let nav_flashing = self
            .nav_flash_until
            .is_some_and(|until| Instant::now() < until);
        if !nav_flashing {
            self.nav_flash_until = None;
        }

        let top_alpha = if self.config.always_show_chrome || self.top_hovered {
            1.0
        } else {
            0.0
        };
        let bottom_alpha = if self.config.always_show_chrome || self.bottom_hovered || nav_flashing
        {
            1.0
        } else {
            0.0
        };

        let active_idx = self.notes.active_idx;
        let total = self.notes.notes.len();
        let has_undo = self.notes.last_deleted.is_some();
        let (_lines, words, chars) = self
            .notes
            .active_note()
            .map(|n| word_and_char_count(&n.content))
            .unwrap_or((0, 0, 0));

        let slide_x = self.current_slide_offset();
        let settings_open = self.settings_window.is_some();

        let hide_tip = if self.config.always_on_top {
            "Unpin to Hide".to_string()
        } else {
            format!("Hide to Tray ({})", self.config.keybinds.hide_window)
        };
        let pin_tip = if self.config.always_on_top {
            format!("Unpin from Top ({})", self.config.keybinds.toggle_always_on_top)
        } else {
            format!("Pin Always on Top ({})", self.config.keybinds.toggle_always_on_top)
        };

        let top_bar = div()
            .w_full()
            .h(px(TOP_BAR_HEIGHT))
            .px(px(14.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("rn_top_drag_zone")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .when(top_alpha > 0.01, |el| {
                        el.child(
                            div()
                                .font(ui_font(false))
                                .text_size(px(11.5))
                                .text_color(with_alpha(p.muted_text, top_alpha))
                                .child(format!("Note {} / {}", active_idx + 1, total)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        GlassIconButton::new("btn_new", GlassIconKind::Plus, p)
                            .size(TOP_BAR_BUTTON_SIZE)
                            .alpha(top_alpha)
                            .tooltip(format!("New Note ({})", self.config.keybinds.new_note))
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |app, cx| {
                                        app.create_and_focus_new_note(window, cx);
                                    });
                                }
                            }),
                    )
                    .child(
                        GlassIconButton::new("btn_grid", GlassIconKind::Grid, p)
                            .size(TOP_BAR_BUTTON_SIZE)
                            .alpha(top_alpha)
                            .tooltip(format!(
                                "At-a-Glance Grid ({})",
                                self.config.keybinds.toggle_grid_view
                            ))
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |app, cx| app.enter_grid_mode(window, cx));
                                }
                            }),
                    )
                    .child(
                        GlassIconButton::new("btn_copy", GlassIconKind::Copy, p)
                            .size(TOP_BAR_BUTTON_SIZE)
                            .alpha(top_alpha)
                            .tooltip(format!("Copy Note ({})", self.config.keybinds.copy_note))
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |app, cx| {
                                        app.execute_in_app_action(InAppAction::CopyNote, window, cx);
                                    });
                                }
                            }),
                    )
                    .child(
                        GlassIconButton::new("btn_pin", GlassIconKind::Pin, p)
                            .size(TOP_BAR_BUTTON_SIZE)
                            .active(self.config.always_on_top)
                            .alpha(top_alpha)
                            .tooltip(pin_tip)
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |app, cx| {
                                        app.execute_in_app_action(
                                            InAppAction::ToggleAlwaysOnTop,
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                    .child(
                        GlassIconButton::new("btn_settings", GlassIconKind::Gear, p)
                            .size(TOP_BAR_BUTTON_SIZE)
                            .active(settings_open)
                            .alpha(top_alpha)
                            .tooltip(format!("Settings ({})", self.config.keybinds.open_settings))
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |app, cx| {
                                        app.open_settings_window(window, cx);
                                    });
                                }
                            }),
                    )
                    .child(
                        GlassIconButton::new("btn_hide", GlassIconKind::Hide, p)
                            .size(TOP_BAR_BUTTON_SIZE)
                            .alpha(top_alpha)
                            .tooltip(hide_tip)
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |app, cx| {
                                        if app.config.always_on_top {
                                            app.show_toast("Pinned on top — unpin to hide");
                                        } else {
                                            app.hide_to_tray(window, cx);
                                        }
                                        cx.notify();
                                    });
                                }
                            }),
                    ),
            );

        let search_strip = if self.search_open {
            let query = self.search_input.read(cx).text().trim().to_ascii_lowercase();
            let matches: Vec<(usize, String)> = if !query.is_empty() {
                self.notes
                    .notes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| n.content.to_ascii_lowercase().contains(&query))
                    .take(5)
                    .map(|(i, n)| (i, n.compact_excerpt(22)))
                    .collect()
            } else {
                Vec::new()
            };

            Some(
                div().pb(px(6.0)).child(
                    GlassCard::new(p)
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().flex_1().child(self.search_input.clone()))
                                .child(
                                    GlassButton::new("btn_close_search", "Close", p).small().on_click({
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |app, cx| {
                                                app.search_open = false;
                                                app.search_input
                                                    .update(cx, |i, cx| i.set_text("", cx));
                                                app.editor.update(cx, |ed, cx| ed.focus(window, cx));
                                                cx.notify();
                                            });
                                        }
                                    }),
                                ),
                        )
                        .when(!matches.is_empty(), |el| {
                            el.child(
                                div()
                                    .pt(px(6.0))
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(5.0))
                                    .children(matches.into_iter().map(|(idx, excerpt)| {
                                        let label = format!("#{} {excerpt}", idx + 1);
                                        let entity = entity.clone();
                                        GlassButton::new(
                                            SharedString::from(format!("search_hit_{idx}")),
                                            label,
                                            p,
                                        )
                                        .small()
                                        .on_click(move |_, window, cx| {
                                            entity.update(cx, |app, cx| {
                                                let dir = if idx > app.notes.active_idx {
                                                    1.0
                                                } else {
                                                    -1.0
                                                };
                                                app.switch_to_note(idx, dir, window, cx);
                                            });
                                        })
                                    })),
                            )
                        }),
                ),
            )
        } else {
            None
        };

        let bottom_bar = div()
            .w_full()
            .h(px(BOTTOM_BAR_HEIGHT))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .when(bottom_alpha > 0.01, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            GlassIconButton::new("nav_prev", GlassIconKind::ChevronLeft, p)
                                .size(BOTTOM_BAR_BUTTON_SIZE)
                                .alpha(bottom_alpha)
                                .tooltip(format!("Previous Note ({})", self.config.keybinds.prev_note))
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |app, cx| {
                                            app.step_note_horizontal(-1, window, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            div()
                                .font(ui_font(false))
                                .text_size(px(11.5))
                                .text_color(with_alpha(p.secondary_text, bottom_alpha))
                                .child(format!("{} / {}", active_idx + 1, total)),
                        )
                        .child(
                            GlassIconButton::new("nav_next", GlassIconKind::ChevronRight, p)
                                .size(BOTTOM_BAR_BUTTON_SIZE)
                                .alpha(bottom_alpha)
                                .tooltip(format!("Next Note ({})", self.config.keybinds.next_note))
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |app, cx| {
                                            app.step_note_horizontal(1, window, cx);
                                        });
                                    }
                                }),
                        )
                        .child(div().w(px(4.0)))
                        .child(
                            GlassPaginationDots::new(
                                "nav_dots",
                                p,
                                total,
                                active_idx,
                                bottom_alpha,
                            )
                            .on_select({
                                let entity = entity.clone();
                                move |target, window, cx| {
                                    entity.update(cx, |app, cx| {
                                        let dir = if target > app.notes.active_idx {
                                            1.0
                                        } else {
                                            -1.0
                                        };
                                        app.switch_to_note(target, dir, window, cx);
                                    });
                                }
                            }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .pr(px(4.0))
                                .font(ui_font(false))
                                .text_size(px(11.0))
                                .text_color(with_alpha(p.muted_text, bottom_alpha))
                                .child(format!("{words}w · {chars}c")),
                        )
                        .child(
                            GlassIconButton::new("nav_search", GlassIconKind::Search, p)
                                .size(BOTTOM_BAR_BUTTON_SIZE)
                                .active(self.search_open)
                                .alpha(bottom_alpha)
                                .tooltip(format!(
                                    "Search Notes ({})",
                                    self.config.keybinds.search_notes
                                ))
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |app, cx| {
                                            app.execute_in_app_action(
                                                InAppAction::SearchNotes,
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                }),
                        )
                        .when(has_undo, |el| {
                            el.child(
                                GlassIconButton::new("nav_undo_del", GlassIconKind::Undo, p)
                                    .size(BOTTOM_BAR_BUTTON_SIZE)
                                    .alpha(bottom_alpha)
                                    .tooltip("Restore Last Deleted Note")
                                    .on_click({
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |app, cx| {
                                                if app.notes.undo_delete() {
                                                    app.notes_version = app.notes_version.wrapping_add(1);
                                                    app.sync_config_note_metadata();
                                                    let _ = app.config.save();
                                                    let text = app
                                                        .notes
                                                        .active_note()
                                                        .map(|n| n.content.clone())
                                                        .unwrap_or_default();
                                                    app.editor.update(cx, |ed, cx| {
                                                        ed.set_content(text, true, cx);
                                                        ed.focus(window, cx);
                                                    });
                                                    app.show_toast("Restored deleted note");
                                                    cx.notify();
                                                }
                                            });
                                        }
                                    }),
                            )
                        })
                        .child(
                            GlassIconButton::new("nav_del", GlassIconKind::Trash, p)
                                .size(BOTTOM_BAR_BUTTON_SIZE)
                                .alpha(bottom_alpha)
                                .tooltip(format!(
                                    "Delete Note ({})",
                                    self.config.keybinds.delete_note
                                ))
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |app, cx| {
                                            app.delete_note_at(active_idx, window, cx);
                                        });
                                    }
                                }),
                        ),
                )
            });

        let resize_grip = div()
            .id("rn_resize_grip")
            .absolute()
            .right_0()
            .bottom_0()
            .size(px(16.0))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, _| {
                    this.resizing_drag = true;
                    this.resize_start_cursor = ev.position;
                    this.resize_start_size = this.editor_logical_size();
                }),
            );

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(top_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(16.0))
                    .py(px(4.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .when_some(search_strip, |el, s| el.child(s))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .left(px(slide_x))
                            .child(self.editor.clone()),
                    ),
            )
            .child(bottom_bar)
            .child(resize_grip)
            .into_any_element()
    }

    fn ensure_grid_preview_cache(&mut self, palette: &gpui_glass_ui::GlassPalette, max_lines: usize) {
        let desired_key = GridPreviewCacheKey {
            notes_version: self.notes_version,
            font_family: self.config.editor_font.clone(),
            font_size_bits: self.config.editor_font_size.to_bits(),
            markdown_highlighting: self.config.markdown_highlighting,
            is_light: palette.is_light,
            max_lines,
        };
        if self.grid_preview_cache_key.as_ref() == Some(&desired_key) {
            return;
        }

        let mut previews = Vec::with_capacity(self.notes.notes.len());
        for note in &self.notes.notes {
            let is_empty = note.content.trim().is_empty();
            let (_, words, chars) = word_and_char_count(&note.content);
            let lines = if is_empty {
                Vec::new()
            } else {
                let raw_lines = note.preview_lines(max_lines);
                let joined = raw_lines.join("\n");
                let styled = build_markdown_lines(
                    &joined,
                    &self.config.editor_font,
                    self.config.editor_font_size,
                    palette,
                    self.config.markdown_highlighting,
                );
                raw_lines
                    .into_iter()
                    .zip(styled)
                    .map(|(l, s)| (SharedString::from(l), s))
                    .collect()
            };
            previews.push(CachedGridNotePreview {
                is_empty,
                words,
                chars,
                lines,
            });
        }
        self.grid_preview_cache = previews;
        self.grid_preview_cache_key = Some(desired_key);
    }

    fn render_grid_view(
        &mut self,
        style: &GlassStyle,
        p: gpui_glass_ui::GlassPalette,
        win_w: f32,
        win_h: f32,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity().clone();
        let note_count = self.notes.notes.len();
        let total_cards = note_count + 1;
        let layout =
            GridLayout::compute(win_w, win_h, self.editor_logical_size(), total_cards);
        self.grid_scroll_y = self.grid_scroll_y.clamp(0.0, layout.max_scroll_y);

        let max_lines =
            ((layout.card_h / (self.config.editor_font_size * 1.2)).ceil() as usize).clamp(12, 80);
        self.ensure_grid_preview_cache(&p, max_lines);

        let (elapsed_secs, anchor_idx, is_closing) = match self.grid_anim_phase {
            GridAnimPhase::PendingOpen => {
                (0.0, self.notes.active_idx.min(total_cards - 1), false)
            }
            GridAnimPhase::Opening { started_at } => (
                started_at.elapsed().as_secs_f32(),
                self.notes.active_idx.min(total_cards - 1),
                false,
            ),
            GridAnimPhase::Idle => (0.0, self.notes.active_idx.min(total_cards - 1), false),
            GridAnimPhase::Closing {
                started_at,
                anchor_card_idx,
                ..
            } => (
                started_at.elapsed().as_secs_f32(),
                anchor_card_idx.min(total_cards - 1),
                true,
            ),
        };

        let [r, g, b] = style.tint_rgb();
        let card_opacity = (0.76 + 0.24 * style.opacity).clamp(0.78, 1.0);
        let note_card_bg = rgba_u8(r, g, b, (card_opacity * 255.0).round() as u8);
        let new_card_bg = rgba_u8(r, g, b, (card_opacity * 0.84 * 255.0).round() as u8);
        let backdrop_image = self.grid_backdrop_image.clone();
        let append_glass_layers =
            |el: gpui::Stateful<gpui::Div>, is_new_card: bool| -> gpui::Stateful<gpui::Div> {
                if let Some(ref backdrop_img) = backdrop_image {
                    let img_for_card = backdrop_img.clone();
                    let corner_radius = style.corner_radius;
                    let veil = if p.is_light {
                        rgba_u8(248, 250, 255, 72)
                    } else {
                        rgba_u8(44, 46, 52, 42)
                    };
                    let tint = if is_new_card {
                        style.fill_color_with_alpha(0.88)
                    } else {
                        style.fill_color()
                    };
                    el.child(
                        canvas(
                            move |_, _, _| {},
                            move |card_bounds, _, window, _| {
                                let viewport_bounds = Bounds::new(
                                    point(px(0.0), px(0.0)),
                                    size(px(win_w), px(win_h)),
                                );
                                let _ = window.paint_image(
                                    card_bounds,
                                    viewport_bounds,
                                    px(corner_radius).into(),
                                    img_for_card.clone(),
                                    0,
                                    false,
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(corner_radius))
                            .bg(veil),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(corner_radius))
                            .bg(tint),
                    )
                    .when(style.pattern != GlassBackgroundPattern::None, |el| {
                        el.child(glass_background_pattern_layer(style))
                    })
                } else {
                    let fallback_bg = if is_new_card {
                        new_card_bg
                    } else {
                        note_card_bg
                    };
                    el.bg(fallback_bg)
                        .when(style.pattern != GlassBackgroundPattern::None, |el| {
                            el.child(glass_background_pattern_layer(style))
                        })
                }
            };
        let default_border = if p.is_light {
            rgba_u8(20, 32, 56, 28)
        } else {
            rgba_u8(255, 255, 255, 26)
        };
        let card_shadow = vec![BoxShadow {
            color: if p.is_light {
                rgba_u8(15, 23, 42, 46)
            } else {
                rgba_u8(0, 0, 0, 128)
            },
            offset: point(px(0.0), px(10.0)),
            blur_radius: px(24.0),
            spread_radius: px(0.0),
            inset: false,
        }];

        let mut render_order: Vec<usize> = (0..total_cards).filter(|&i| i != anchor_idx).collect();
        render_order.push(anchor_idx);

        let mut card_elements: Vec<AnyElement> = Vec::with_capacity(total_cards);
        for card_idx in render_order {
            let target_canvas = layout.card_target_pos(card_idx);
            let target_vp = [target_canvas[0], target_canvas[1] - self.grid_scroll_y];
            let ([x, y], card_alpha) = compute_grid_card_motion(
                self.grid_anim_phase,
                elapsed_secs,
                card_idx,
                anchor_idx,
                self.grid_origin_logical,
                target_vp,
            );

            if card_alpha <= 0.005
                || (matches!(self.grid_anim_phase, GridAnimPhase::Idle)
                    && (y + layout.card_h < -32.0 || y > win_h + 32.0))
            {
                continue;
            }

            let is_hovered = !is_closing && self.grid_hovered_idx == Some(card_idx);
            let is_kb_selected = self.grid_keyboard_nav && card_idx == self.grid_selected_idx;
            let is_active = card_idx == self.notes.active_idx;
            let border_color = if is_hovered || is_kb_selected {
                with_alpha(p.accent_fill, 0.85)
            } else {
                default_border
            };

            if card_idx < note_count {
                let note = &self.notes.notes[card_idx];
                let Some(cached) = self.grid_preview_cache.get(card_idx) else {
                    continue;
                };
                let rel_time = format_relative_time(note.modified_epoch);

                let preview_el: AnyElement = if cached.is_empty {
                    div()
                        .font(editor_font(&self.config.editor_font, false, false))
                        .text_size(px(self.config.editor_font_size))
                        .text_color(p.muted_text)
                        .child("Empty note")
                        .into_any_element()
                } else {
                    let line_els = cached.lines.iter().map(|(line_text, styled)| {
                        let lh = (styled.font_size * 1.42).round();
                        if line_text.is_empty() {
                            div()
                                .w_full()
                                .h(px(lh))
                                .when_some(styled.line_bg, |el, bg| el.bg(bg))
                                .into_any_element()
                        } else {
                            div()
                                .w_full()
                                .min_w_0()
                                .text_size(px(styled.font_size))
                                .line_height(px(lh))
                                .when_some(styled.line_bg, |el, bg| el.bg(bg).rounded(px(4.0)))
                                .child(
                                    StyledText::new(line_text.clone())
                                        .with_runs(styled.runs.clone()),
                                )
                                .into_any_element()
                        }
                    });
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .children(line_els)
                        .into_any_element()
                };

                let card = append_glass_layers(
                    div()
                        .id(SharedString::from(format!("flyout_note_{card_idx}")))
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(layout.card_w))
                        .h(px(layout.card_h))
                        .rounded(px(style.corner_radius))
                        .border_1()
                        .border_color(border_color)
                        .shadow(card_shadow.clone())
                        .overflow_hidden()
                        .cursor_pointer()
                        .opacity(card_alpha)
                        .flex()
                        .flex_col(),
                    false,
                )
                    .on_hover({
                        let entity = entity.clone();
                        move |hovered, _, cx| {
                            entity.update(cx, |app, cx| {
                                let next = if *hovered {
                                    app.grid_keyboard_nav = false;
                                    Some(card_idx)
                                } else if app.grid_hovered_idx == Some(card_idx) {
                                    None
                                } else {
                                    return;
                                };
                                if app.grid_hovered_idx != next {
                                    app.grid_hovered_idx = next;
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            cx.stop_propagation();
                            entity.update(cx, |app, cx| {
                                if matches!(app.grid_anim_phase, GridAnimPhase::Closing { .. }) {
                                    return;
                                }
                                app.switch_to_note(card_idx, 0.0, window, cx);
                                app.begin_exit_grid_mode(true, app.notes.active_idx, window, cx);
                            });
                        }
                    })
                    .child(
                        div()
                            .w_full()
                            .h(px(TOP_BAR_HEIGHT))
                            .px(px(14.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font(ui_font(false))
                                    .text_size(px(11.5))
                                    .text_color(if is_active {
                                        p.accent_text
                                    } else {
                                        with_alpha(p.muted_text, 0.85)
                                    })
                                    .child(format!("#{} · {}", card_idx + 1, rel_time)),
                            )
                            .when(is_hovered, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            GlassIconButton::new(
                                                SharedString::from(format!("g_copy_{card_idx}")),
                                                GlassIconKind::Copy,
                                                p,
                                            )
                                            .size(28.0)
                                            .icon_size(14.0)
                                            .tooltip("Copy Note")
                                            .on_click({
                                                let entity = entity.clone();
                                                move |_, _, cx| {
                                                    cx.stop_propagation();
                                                    entity.update(cx, |app, cx| {
                                                        if let Some(n) =
                                                            app.notes.notes.get(card_idx)
                                                        {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    n.content.clone(),
                                                                ),
                                                            );
                                                            app.show_toast(
                                                                "Copied note to clipboard",
                                                            );
                                                            cx.notify();
                                                        }
                                                    });
                                                }
                                            }),
                                        )
                                        .child(
                                            GlassIconButton::new(
                                                SharedString::from(format!("g_del_{card_idx}")),
                                                GlassIconKind::Trash,
                                                p,
                                            )
                                            .size(28.0)
                                            .icon_size(14.0)
                                            .tooltip("Delete Note")
                                            .on_click({
                                                let entity = entity.clone();
                                                move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    entity.update(cx, |app, cx| {
                                                        app.delete_note_at(card_idx, window, cx);
                                                    });
                                                }
                                            }),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .px(px(16.0))
                            .py(px(4.0))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(preview_el),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(BOTTOM_BAR_HEIGHT))
                            .px(px(14.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(if is_hovered {
                                div()
                                    .font(ui_font(false))
                                    .text_size(px(11.0))
                                    .text_color(p.muted_text)
                                    .child(format!("{}w · {}c", cached.words, cached.chars))
                                    .into_any_element()
                            } else {
                                div().into_any_element()
                            })
                            .when(is_active, |el| {
                                el.child(
                                    div()
                                        .font(ui_font(true))
                                        .text_size(px(11.0))
                                        .text_color(p.accent_text)
                                        .child("Current"),
                                )
                            }),
                    );
                card_elements.push(card.into_any_element());
            } else {
                let badge_bg = with_alpha(p.accent_fill, if is_hovered { 0.22 } else { 0.14 });
                let badge_border = with_alpha(p.accent_fill, if is_hovered { 0.65 } else { 0.35 });
                let new_card = append_glass_layers(
                    div()
                        .id("flyout_new_note_card")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(layout.card_w))
                        .h(px(layout.card_h))
                        .rounded(px(style.corner_radius))
                        .border_1()
                        .border_color(border_color)
                        .shadow(card_shadow.clone())
                        .overflow_hidden()
                        .cursor_pointer()
                        .opacity(card_alpha)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(14.0)),
                    true,
                )
                    .on_hover({
                        let entity = entity.clone();
                        move |hovered, _, cx| {
                            entity.update(cx, |app, cx| {
                                let next = if *hovered {
                                    app.grid_keyboard_nav = false;
                                    Some(card_idx)
                                } else if app.grid_hovered_idx == Some(card_idx) {
                                    None
                                } else {
                                    return;
                                };
                                if app.grid_hovered_idx != next {
                                    app.grid_hovered_idx = next;
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            cx.stop_propagation();
                            entity.update(cx, |app, cx| {
                                if matches!(app.grid_anim_phase, GridAnimPhase::Closing { .. }) {
                                    return;
                                }
                                app.create_and_focus_new_note(window, cx);
                            });
                        }
                    })
                    .child(
                        div()
                            .size(px(52.0))
                            .rounded(px(26.0))
                            .bg(badge_bg)
                            .border_1()
                            .border_color(badge_border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(GlassIcon::new(GlassIconKind::Plus, p.accent_text).size(px(22.0))),
                    )
                    .child(
                        div()
                            .font(ui_font(true))
                            .text_size(px(14.5))
                            .text_color(p.primary_text)
                            .child("New Note"),
                    );
                card_elements.push(new_card.into_any_element());
            }
        }

        let scrollbar_alpha = match self.grid_anim_phase {
            GridAnimPhase::PendingOpen => 0.0,
            GridAnimPhase::Opening { started_at } => {
                (started_at.elapsed().as_secs_f32() / GRID_FLYOUT_OPEN_SECS).clamp(0.0, 1.0)
            }
            GridAnimPhase::Idle => 1.0,
            GridAnimPhase::Closing { started_at, .. } => {
                let close_span = (GRID_FLYOUT_CLOSE_SECS + GRID_FLYOUT_MAX_STAGGER_SECS).max(0.001);
                (1.0 - started_at.elapsed().as_secs_f32() / close_span).clamp(0.0, 1.0)
            }
        };

        let scrollbar_el = if layout.max_scroll_y > 0.0 && scrollbar_alpha > 0.01 {
            let track_pad = 16.0_f32;
            let track_h = (win_h - track_pad * 2.0).max(40.0);
            let thumb_h = ((win_h / layout.content_h) * track_h).clamp(36.0, track_h);
            let ratio = (self.grid_scroll_y / layout.max_scroll_y).clamp(0.0, 1.0);
            let thumb_top = track_pad + ratio * (track_h - thumb_h);
            let thumb_color = if p.is_light {
                rgba_u8(20, 32, 56, 84)
            } else {
                rgba_u8(255, 255, 255, 92)
            };
            Some(
                div()
                    .absolute()
                    .right(px(8.0))
                    .top(px(thumb_top))
                    .w(px(6.0))
                    .h(px(thumb_h))
                    .rounded(px(3.0))
                    .bg(with_alpha(thumb_color, scrollbar_alpha)),
            )
        } else {
            None
        };

        div()
            .id("grid_backdrop")
            .relative()
            .size_full()
            .overflow_hidden()
            .on_click({
                let entity = entity.clone();
                move |_, window, cx| {
                    entity.update(cx, |app, cx| {
                        if !matches!(app.grid_anim_phase, GridAnimPhase::Closing { .. }) {
                            app.begin_exit_grid_mode(true, app.notes.active_idx, window, cx);
                        }
                    });
                }
            })
            .children(card_elements)
            .when_some(scrollbar_el, |el, sb| el.child(sb))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        compute_grid_card_motion, Duration, GridAnimPhase, GridLayout, RapidNotesApp,
        GRID_FLYOUT_CLOSE_SECS, GRID_FLYOUT_MAX_STAGGER_SECS, GRID_FLYOUT_OPEN_SECS,
        GRID_OUTER_PAD,
    };
    use std::time::Instant;

    #[test]
    fn test_grid_layout_preserves_editor_card_size_and_scroll_bounds() {
        let two = GridLayout::compute(1920.0, 1040.0, [580.0, 440.0], 2);
        assert_eq!(two.card_w, 580.0);
        assert_eq!(two.card_h, 440.0);
        assert_eq!(two.cols, 2);
        assert_eq!(two.rows, 1);
        assert_eq!(two.max_scroll_y, 0.0);
        let p0 = two.card_target_pos(0);
        let p1 = two.card_target_pos(1);
        assert!((p0[1] - (1040.0 - 440.0) * 0.5).abs() < 0.01);
        assert!((p1[0] - (p0[0] + 580.0 + 24.0)).abs() < 0.01);

        let six = GridLayout::compute(1920.0, 1040.0, [580.0, 440.0], 6);
        assert_eq!(six.cols, 3);
        assert_eq!(six.rows, 2);
        assert_eq!(six.max_scroll_y, 0.0);

        let nine = GridLayout::compute(1920.0, 1040.0, [580.0, 440.0], 9);
        assert_eq!(nine.cols, 3);
        assert_eq!(nine.rows, 3);
        assert!(nine.max_scroll_y > 0.0);
        assert_eq!(nine.start_y, GRID_OUTER_PAD);

        let init_scroll = nine.initial_scroll_y_for(8, 1040.0);
        assert!(init_scroll > 0.0 && init_scroll <= nine.max_scroll_y);

        let revealed_top = nine.scroll_y_to_reveal(0, init_scroll, 1040.0);
        assert_eq!(revealed_top, 0.0);
        let revealed_bottom = nine.scroll_y_to_reveal(8, 0.0, 1040.0);
        assert!((revealed_bottom - nine.max_scroll_y).abs() < 0.01);

        let clamped = GridLayout::compute(500.0, 380.0, [900.0, 700.0], 2);
        assert_eq!(clamped.card_w, 500.0 - GRID_OUTER_PAD * 2.0);
        assert_eq!(clamped.card_h, 380.0 - GRID_OUTER_PAD * 2.0);
        assert_eq!(clamped.cols, 1);
    }

    #[test]
    fn test_grid_flyout_card_motion_open_and_close() {
        let origin = [670.0, 300.0];
        let target = [120.0, 60.0];

        let (p_anchor_pending, a_anchor_pending) = compute_grid_card_motion(
            GridAnimPhase::PendingOpen,
            0.0,
            1,
            1,
            origin,
            target,
        );
        assert_eq!(p_anchor_pending, origin);
        assert_eq!(a_anchor_pending, 1.0);

        let (p_other_pending, a_other_pending) = compute_grid_card_motion(
            GridAnimPhase::PendingOpen,
            0.0,
            0,
            1,
            origin,
            target,
        );
        assert_eq!(p_other_pending, origin);
        assert_eq!(a_other_pending, 0.0);

        let open_phase = GridAnimPhase::Opening {
            started_at: Instant::now(),
        };
        let (p_start, a_start) =
            compute_grid_card_motion(open_phase, 0.0, 0, 1, origin, target);
        assert_eq!(p_start, origin);
        assert_eq!(a_start, 0.0);

        let (p_mid, a_mid) =
            compute_grid_card_motion(open_phase, 0.12, 0, 1, origin, target);
        assert!(p_mid[0] < origin[0] && p_mid[0] > target[0]);
        assert!(p_mid[1] < origin[1] && p_mid[1] > target[1]);
        assert!(a_mid > 0.0 && a_mid <= 1.0);

        let (p_end, a_end) = compute_grid_card_motion(
            open_phase,
            GRID_FLYOUT_OPEN_SECS + GRID_FLYOUT_MAX_STAGGER_SECS,
            0,
            1,
            origin,
            target,
        );
        assert_eq!(p_end, target);
        assert_eq!(a_end, 1.0);

        let close_phase = GridAnimPhase::Closing {
            started_at: Instant::now(),
            focus_editor: true,
            anchor_card_idx: 2,
        };
        let close_span = GRID_FLYOUT_CLOSE_SECS + GRID_FLYOUT_MAX_STAGGER_SECS;

        let (p_close_start, a_close_start) =
            compute_grid_card_motion(close_phase, 0.0, 0, 2, origin, target);
        assert_eq!(p_close_start, target);
        assert_eq!(a_close_start, 1.0);

        let (p_close_mid, a_close_mid) =
            compute_grid_card_motion(close_phase, close_span * 0.5, 0, 2, origin, target);
        assert!(p_close_mid[0] < origin[0] && p_close_mid[0] > target[0]);
        assert!(p_close_mid[1] < origin[1] && p_close_mid[1] > target[1]);
        assert!(a_close_mid > 0.0 && a_close_mid <= 1.0);

        let (p_close_anchor, a_close_anchor) =
            compute_grid_card_motion(close_phase, close_span, 2, 2, origin, target);
        assert_eq!(p_close_anchor, origin);
        assert_eq!(a_close_anchor, 1.0);

        let (p_close_other, a_close_other) =
            compute_grid_card_motion(close_phase, close_span, 0, 2, origin, target);
        assert_eq!(p_close_other, origin);
        assert_eq!(a_close_other, 0.0);
    }

    #[test]
    fn test_should_hide_never_closes_when_initial_focus_not_yet_granted_over_summon_window() {
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            false,
            Duration::from_millis(1500),
            5,
            0,
            false,
            false,
            Some(100),
            Some(200),
            Some(200),
        ));
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            false,
            Duration::from_millis(1500),
            5,
            0,
            false,
            false,
            Some(100),
            None,
            Some(300),
        ));
    }

    #[test]
    fn test_should_hide_respects_settle_window_then_closes_after_focus_loss() {
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            true,
            Duration::from_millis(80),
            5,
            0,
            false,
            false,
            Some(100),
            Some(200),
            Some(300),
        ));
        assert!(RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            true,
            Duration::from_millis(120),
            5,
            0,
            false,
            false,
            Some(100),
            None,
            Some(300),
        ));
    }

    #[test]
    fn test_should_hide_closes_if_third_window_activated_even_without_initial_focus() {
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            false,
            Duration::from_millis(799),
            5,
            0,
            false,
            false,
            Some(100),
            Some(200),
            Some(300),
        ));
        assert!(RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            false,
            Duration::from_millis(800),
            5,
            0,
            false,
            false,
            Some(100),
            Some(200),
            Some(300),
        ));
    }

    #[test]
    fn test_should_hide_guards_disabled_settings_resize_uncloak_and_startup() {
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            true,
            false,
            true,
            Duration::from_millis(500),
            5,
            0,
            false,
            false,
            Some(100),
            None,
            Some(300),
        ));
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            false,
            false,
            false,
            true,
            Duration::from_millis(500),
            5,
            0,
            false,
            false,
            Some(100),
            None,
            Some(300),
        ));
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            true,
            true,
            Duration::from_millis(500),
            5,
            0,
            false,
            false,
            Some(100),
            None,
            Some(100),
        ));
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            true,
            Duration::from_millis(500),
            5,
            0,
            false,
            true,
            Some(100),
            None,
            Some(300),
        ));
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            true,
            Duration::from_millis(500),
            5,
            0,
            true,
            false,
            Some(100),
            None,
            Some(300),
        ));
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            true,
            Duration::from_millis(500),
            5,
            1,
            false,
            false,
            Some(100),
            None,
            Some(300),
        ));
        assert!(!RapidNotesApp::should_hide_on_focus_loss(
            true,
            false,
            false,
            true,
            Duration::from_millis(500),
            4,
            0,
            false,
            false,
            Some(100),
            None,
            Some(300),
        ));
    }
}
