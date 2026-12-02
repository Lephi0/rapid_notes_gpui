#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod editor;
mod format_panel;
mod glance_view;
mod keybinds;
mod markdown;
mod math;
mod notes;
mod overlay_windows;
mod settings_view;
mod tray;

use config::{AppConfig, NoteThemeOverride, OpenMonitor};
use editor::MarkdownEditor;
use glance_view::{
    render_glance_card_surface, GlanceAction, GlanceBackdropView, GlanceCardKind, GlanceCardState,
    GlanceCardWindowView,
};
use format_panel::{ContextMenuKeybinds, CONTEXT_MENU_HEIGHT, CONTEXT_MENU_WIDTH};
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, CursorStyle, DispatchPhase, Entity,
    FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Point, QuitMode, Render,
    RenderImage, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    StyledText, TextRun, WeakEntity, Window, WindowControlArea, WindowHandle, canvas, div,
    prelude::FluentBuilder as _, px, size,
};
use gpui_glass_ui::{
    batch_move_windows_px, capture_blurred_region_image, clamp_popup_pos_to_monitor_px,
    configure_no_activate_overlay_window, configure_tray_only_window, editor_font, extract_hwnd,
    flush_dwm, focus_window, get_cursor_monitor_work_area_px, get_cursor_pos_px,
    get_foreground_hwnd, get_monitor_full_rect_for_hwnd, get_monitor_work_area_for_hwnd,
    get_primary_monitor_work_area_px, get_window_frame_overhead_px, get_window_pos_px,
    get_window_rect_px, glass_overlay_window_options, glass_surface_container,
    glass_window_options, hide_window, is_pos_on_any_monitor, is_window_foreground,
    is_windows_light_theme, position_window_px_no_activate, prepare_window_cloaked_at_px,
    register_glass_fonts, resize_window_px, resolve_window_pos_in_work_area, rgba_u8,
    set_window_always_on_top, set_window_border_color, set_window_cloaked,
    set_window_pos_px_checked, show_overlay_window_px_no_activate, show_window_at_px,
    show_window_to_front, stack_windows_z_order, sync_window_blur, trim_process_working_set,
    ui_font, unregister_raw_keyboard_input, wake_cloaked_window, BackgroundMode,
    GlassBackgroundPattern, GlassIcon, GlassIconButton, GlassIconKind, GlassStyle,
    GlassTextInput, GlassTintPreset, GlassToastPill, GlassWindowBackdrop,
};
use keybinds::{
    match_in_app_action, normalize_shortcut, GlobalHotkeyController, InAppAction,
    ScrollNoteSwitcher, SharedWakeState,
};
use markdown::{build_markdown_lines, StyledMarkdownLine};
use notes::{format_relative_time, word_and_char_count, NoteStore};
use overlay_windows::{ContextMenuOverlayState, ContextMenuOverlayView};
use settings_view::{
    NoteAppearanceAction, NoteAppearanceSharedState, NoteAppearanceWindowView, RecordingTarget,
    SettingsAction, SettingsSharedState, SettingsTab, SettingsWindowView,
    NOTE_APPEARANCE_WINDOW_HEIGHT, NOTE_APPEARANCE_WINDOW_TITLE, NOTE_APPEARANCE_WINDOW_WIDTH,
    OPTIONS_WINDOW_HEIGHT, OPTIONS_WINDOW_TITLE, OPTIONS_WINDOW_WIDTH,
};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};
use tray::{TrayAction, TrayController};

const APP_WINDOW_TITLE: &str = "Rapid Notes (GPUI)";
const NOTE_CONTENT_PADDING: f32 = 32.0;
const CHROME_HOVER_TRIGGER: f32 = 16.0;
const TOP_BAR_HEIGHT: f32 = 44.0;
const BOTTOM_BAR_HEIGHT: f32 = 42.0;
const TOP_BAR_BUTTON_SIZE: f32 = 32.0;
const BOTTOM_BAR_BUTTON_SIZE: f32 = 30.0;
const RESIZE_EDGE_THICKNESS: f32 = 6.0;
const RESIZE_CORNER_SIZE: f32 = 12.0;
const WINDOW_MIN_WIDTH: f32 = 360.0;
const WINDOW_MAX_WIDTH: f32 = 1200.0;
const WINDOW_MIN_HEIGHT: f32 = 280.0;
const WINDOW_MAX_HEIGHT: f32 = 900.0;
const GRID_OUTER_PAD: f32 = 40.0;
const GRID_CARD_GAP: f32 = 44.0;
const GRID_FLYOUT_OPEN_SECS: f32 = 0.24;
const GRID_FLYOUT_CLOSE_SECS: f32 = 0.24;
const GRID_FLYOUT_STAGGER_SECS: f32 = 0.018;
const GRID_FLYOUT_MAX_STAGGER_SECS: f32 = 0.072;
const SLIDE_ANIM_SECS: f32 = 0.16;
const MAX_GLANCE_PREWARM_POOL: usize = 16;
const GLANCE_PREWARM_DELAY: Duration = Duration::from_millis(120);
const GLANCE_PREWARM_INTERVAL: Duration = Duration::from_millis(45);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl ResizeEdge {
    fn has_north(self) -> bool {
        matches!(self, Self::North | Self::NorthEast | Self::NorthWest)
    }

    fn has_south(self) -> bool {
        matches!(self, Self::South | Self::SouthEast | Self::SouthWest)
    }

    fn has_east(self) -> bool {
        matches!(self, Self::East | Self::NorthEast | Self::SouthEast)
    }

    fn has_west(self) -> bool {
        matches!(self, Self::West | Self::NorthWest | Self::SouthWest)
    }

    fn cursor_style(self) -> CursorStyle {
        match self {
            Self::West | Self::East => CursorStyle::ResizeLeftRight,
            Self::North | Self::South => CursorStyle::ResizeUpDown,
            Self::NorthWest | Self::SouthEast => CursorStyle::ResizeUpLeftDownRight,
            Self::NorthEast | Self::SouthWest => CursorStyle::ResizeUpRightDownLeft,
        }
    }
}

fn compute_resize_rect(
    edge: ResizeEdge,
    start_rect_px: [i32; 4],
    start_size_logical: [f32; 2],
    start_cursor_px: [i32; 2],
    cur_cursor_px: [i32; 2],
    scale: f32,
) -> ([f32; 2], [i32; 2], [i32; 2]) {
    let scale = scale.max(1.0);
    let dx_logical = (cur_cursor_px[0] - start_cursor_px[0]) as f32 / scale;
    let dy_logical = (cur_cursor_px[1] - start_cursor_px[1]) as f32 / scale;

    let raw_w = if edge.has_east() {
        start_size_logical[0] + dx_logical
    } else if edge.has_west() {
        start_size_logical[0] - dx_logical
    } else {
        start_size_logical[0]
    };
    let raw_h = if edge.has_south() {
        start_size_logical[1] + dy_logical
    } else if edge.has_north() {
        start_size_logical[1] - dy_logical
    } else {
        start_size_logical[1]
    };

    let new_w = raw_w.clamp(WINDOW_MIN_WIDTH, WINDOW_MAX_WIDTH).round();
    let new_h = raw_h.clamp(WINDOW_MIN_HEIGHT, WINDOW_MAX_HEIGHT).round();
    let base_w_px = start_rect_px[2] - start_rect_px[0];
    let base_h_px = start_rect_px[3] - start_rect_px[1];
    let extra_w_px = base_w_px - (start_size_logical[0] * scale).round() as i32;
    let extra_h_px = base_h_px - (start_size_logical[1] * scale).round() as i32;
    let new_w_px = ((new_w * scale).round() as i32 + extra_w_px).max(1);
    let new_h_px = ((new_h * scale).round() as i32 + extra_h_px).max(1);

    let new_left_px = if edge.has_west() {
        start_rect_px[2] - new_w_px
    } else {
        start_rect_px[0]
    };
    let new_top_px = if edge.has_north() {
        start_rect_px[3] - new_h_px
    } else {
        start_rect_px[1]
    };

    ([new_w, new_h], [new_left_px, new_top_px], [new_w_px, new_h_px])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Editor,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GridCloseAction {
    KeepActive,
    SelectNote(usize),
    CreateNewNote,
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
        close_action: GridCloseAction,
    },
}

struct GlanceCardWindowEntry {
    card_idx: usize,
    handle: WindowHandle<GlanceCardWindowView>,
    entity: WeakEntity<GlanceCardWindowView>,
    hwnd: Option<isize>,
    cloaked: bool,
    last_pos_px: Option<[i32; 2]>,
    synced_is_light: bool,
    synced_always_on_top: bool,
}

struct GlanceBackdropWindowEntry {
    handle: WindowHandle<GlanceBackdropView>,
    entity: WeakEntity<GlanceBackdropView>,
    hwnd: Option<isize>,
    warmup_frames: u8,
    cloaked: bool,
}

struct NativeOverlayEntry<V: 'static> {
    handle: WindowHandle<V>,
    entity: WeakEntity<V>,
    hwnd: Option<isize>,
    visible: bool,
    cloaked: bool,
    warmup_frames: u8,
    last_rect_px: Option<([i32; 2], [i32; 2])>,
    synced_is_light: bool,
    synced_always_on_top: bool,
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
    theme_version: u64,
    markdown_highlighting: bool,
    windows_is_light: bool,
    card_h_bits: u32,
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
            for ov in config.note_themes.values_mut() {
                if let Some(ref mut font) = ov.editor_font {
                    *font = register_glass_fonts(cx, font);
                }
            }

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
    hidden_at: Option<Instant>,

    // Persistence tracking
    last_observed_pos_px: Option<[i32; 2]>,
    pos_dirty_since: Option<Instant>,
    notes_dirty_since: Option<Instant>,

    // View & Grid overlay state
    view_mode: ViewMode,
    saved_editor_pos_px: Option<[i32; 2]>,
    pending_cloak_rect_px: Option<([i32; 2], [i32; 2])>,
    uncloak_frames_remaining: u8,
    cloak_started_this_frame: bool,
    search_open: bool,
    search_input: Entity<GlassTextInput>,
    search_selected_idx: usize,
    grid_selected_idx: usize,
    grid_origin_logical: [f32; 2],
    grid_scroll_y: f32,
    grid_anim_phase: GridAnimPhase,
    grid_hovered_idx: Option<usize>,
    grid_keyboard_nav: bool,
    notes_version: u64,
    theme_version: u64,
    grid_preview_cache_key: Option<GridPreviewCacheKey>,
    grid_preview_cache: Vec<CachedGridNotePreview>,
    glance_main_card_idx: usize,
    glance_work_rect_px: [i32; 4],
    glance_monitor_rect_px: [i32; 4],
    glance_scale_factor: f32,
    glance_origin_px: [i32; 2],
    glance_card_size_logical: [f32; 2],
    glance_card_size_px: [i32; 2],
    glance_card_windows: Vec<GlanceCardWindowEntry>,
    glance_backdrop_window: Option<GlanceBackdropWindowEntry>,
    glance_warmup_frames: u8,
    glance_needs_backdrop: bool,
    glance_pooled_windows: Vec<GlanceCardWindowEntry>,
    glance_pool_card_size_px: Option<[i32; 2]>,
    glance_prewarm_ready: bool,
    glance_last_prewarm_at: Option<Instant>,
    glance_finalize_frames: u8,
    glance_pending_finalize_focus: bool,
    pending_trim_frames: u8,

    // Editor & animations
    editor: Entity<MarkdownEditor>,
    slide_started_at: Option<Instant>,
    slide_dir: f32,
    scroll_note_switcher: ScrollNoteSwitcher,
    nav_flash_until: Option<Instant>,
    toast: Option<(String, Instant)>,
    top_hovered: bool,
    bottom_hovered: bool,
    top_overlay_backdrop: Option<ChromeOverlayBackdrop>,
    bottom_overlay_backdrop: Option<ChromeOverlayBackdrop>,
    stale_overlay_backdrops: Vec<Arc<RenderImage>>,
    context_menu_overlay: Option<NativeOverlayEntry<ContextMenuOverlayView>>,

    // Resize grip state
    resize_drag_edge: Option<ResizeEdge>,
    resize_start_cursor_px: [i32; 2],
    resize_start_rect_px: [i32; 4],
    resize_start_size: [f32; 2],
    resize_start_scale: f32,

    // Secondary Settings & Note Appearance windows
    settings_window: Option<(
        WindowHandle<SettingsWindowView>,
        WeakEntity<SettingsWindowView>,
        Option<isize>,
    )>,
    note_appearance_window: Option<(
        WindowHandle<NoteAppearanceWindowView>,
        WeakEntity<NoteAppearanceWindowView>,
        Option<isize>,
        String,
    )>,
    last_deleted_theme: Option<(String, NoteThemeOverride)>,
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

        let active_filename = notes.active_filename();
        let glass_style =
            config.effective_glass_style_for_note(active_filename.as_deref(), windows_is_light);
        let palette = glass_style.palette();
        let active_font = config
            .effective_editor_font_for_note(active_filename.as_deref())
            .to_string();
        let active_font_size = config.effective_editor_font_size_for_note(active_filename.as_deref());

        let initial_content = notes
            .active_note()
            .map(|n| n.content.clone())
            .unwrap_or_default();

        let self_entity = cx.entity().clone();
        let main_win_handle = window.window_handle();
        let editor = cx.new(|cx| {
            let entity_for_change = self_entity.clone();
            let entity_for_math = self_entity.clone();
            let entity_for_ctx_menu = self_entity.clone();
            MarkdownEditor::new(
                initial_content,
                palette,
                active_font,
                active_font_size,
                config.markdown_highlighting,
                config.inline_math,
                config.keybinds.scroll_switch_modifier,
                move |new_text, _window, cx| {
                    entity_for_change.update(cx, |app, cx| {
                        app.sync_active_note_content_from_editor(new_text, cx);
                    });
                },
                move |copied_val, _window, cx| {
                    entity_for_math.update(cx, |app, cx| {
                        app.show_toast(format!("Copied {copied_val}"));
                        cx.notify();
                    });
                },
                move |click_pos, _window, cx| {
                    let entity = entity_for_ctx_menu.clone();
                    cx.defer(move |cx| {
                        let _ = main_win_handle.update(cx, |_, win, cx| {
                            entity.update(cx, |app, cx| {
                                app.open_editor_context_menu(click_pos, win, cx);
                            });
                        });
                    });
                },
                cx,
            )
        });

        let search_input = cx.new(|cx| {
            let entity_for_search = self_entity.clone();
            GlassTextInput::new("Search notes...", "", palette, cx)
                .borderless(true)
                .font_size(13.0)
                .on_change(move |_, _, cx| {
                    entity_for_search.update(cx, |app, cx| {
                        app.search_selected_idx = 0;
                        cx.notify();
                    });
                })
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
            hidden_at: start_hidden.then(Instant::now),
            last_observed_pos_px: Some(target_px),
            pos_dirty_since: None,
            notes_dirty_since: None,
            view_mode: ViewMode::Editor,
            saved_editor_pos_px: None,
            pending_cloak_rect_px: None,
            uncloak_frames_remaining: 0,
            cloak_started_this_frame: false,
            search_open: false,
            search_input,
            search_selected_idx: 0,
            grid_selected_idx,
            grid_origin_logical: [0.0, 0.0],
            grid_scroll_y: 0.0,
            grid_anim_phase: GridAnimPhase::Idle,
            grid_hovered_idx: None,
            grid_keyboard_nav: false,
            notes_version: 0,
            theme_version: 0,
            grid_preview_cache_key: None,
            grid_preview_cache: Vec::new(),
            glance_main_card_idx: 0,
            glance_work_rect_px: [0, 0, 1920, 1040],
            glance_monitor_rect_px: [0, 0, 1920, 1080],
            glance_scale_factor: ppp,
            glance_origin_px: target_px,
            glance_card_size_logical: editor_size,
            glance_card_size_px: size_px,
            glance_card_windows: Vec::new(),
            glance_backdrop_window: None,
            glance_warmup_frames: 0,
            glance_needs_backdrop: false,
            glance_pooled_windows: Vec::new(),
            glance_pool_card_size_px: None,
            glance_prewarm_ready: false,
            glance_last_prewarm_at: None,
            glance_finalize_frames: 0,
            glance_pending_finalize_focus: false,
            pending_trim_frames: 0,
            editor: editor.clone(),
            slide_started_at: None,
            slide_dir: 0.0,
            scroll_note_switcher: ScrollNoteSwitcher::default(),
            nav_flash_until: None,
            toast: None,
            top_hovered: false,
            bottom_hovered: false,
            top_overlay_backdrop: None,
            bottom_overlay_backdrop: None,
            stale_overlay_backdrops: Vec::new(),
            context_menu_overlay: None,
            resize_drag_edge: None,
            resize_start_cursor_px: [0, 0],
            resize_start_rect_px: [0, 0, 0, 0],
            resize_start_size: editor_size,
            resize_start_scale: ppp,
            settings_window: None,
            note_appearance_window: None,
            last_deleted_theme: None,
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

        cx.observe(&editor, |_, _, cx| cx.notify()).detach();

        // Background event-driven loop: sleeps with 0% CPU when hidden until woken by hotkey/tray,
        // and runs periodic focus/save/animation ticks only when active.
        let view = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| loop {
                let sleep_mode = view.update(cx, |app, _| {
                    if app.has_pending_glance_work()
                        || app.glance_finalize_frames > 0
                        || app.has_overlay_warmup()
                    {
                        Some(Duration::from_millis(8))
                    } else if app.uncloak_frames_remaining > 0
                        || app.startup_frames < 5
                        || app.startup_hide_after_warmup
                        || app.slide_started_at.is_some()
                        || app.focus_retry_remaining > 0
                        || app.toast.is_some()
                        || app.pending_trim_frames > 0
                    {
                        Some(Duration::from_millis(16))
                    } else if app.can_prewarm_glance_pool() {
                        Some(GLANCE_PREWARM_INTERVAL)
                    } else if app.top_hovered || app.bottom_hovered || app.is_context_menu_open() {
                        Some(Duration::from_millis(60))
                    } else if !app.window_hidden
                        || app.notes_dirty_since.is_some()
                        || app.pos_dirty_since.is_some()
                        || app.nav_flash_until.is_some()
                        || app.settings_window.is_some()
                        || app.note_appearance_window.is_some()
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

    fn has_pending_glance_work(&self) -> bool {
        self.view_mode == ViewMode::Grid
            && (self.is_grid_animating()
                || self.glance_warmup_frames > 0
                || self.glance_needs_backdrop
                || self
                    .glance_backdrop_window
                    .as_ref()
                    .is_some_and(|b| b.warmup_frames > 0))
    }

    fn has_overlay_warmup(&self) -> bool {
        self.context_menu_overlay
            .as_ref()
            .is_some_and(|o| o.visible && o.warmup_frames > 0)
    }

    fn owns_hwnd(&self, raw: isize) -> bool {
        self.hwnd == Some(raw)
            || self
                .context_menu_overlay
                .as_ref()
                .is_some_and(|o| o.hwnd == Some(raw))
            || self
                .glance_backdrop_window
                .as_ref()
                .is_some_and(|b| b.hwnd == Some(raw))
            || self.glance_card_windows.iter().any(|c| c.hwnd == Some(raw))
            || self.glance_pooled_windows.iter().any(|c| c.hwnd == Some(raw))
            || self
                .settings_window
                .as_ref()
                .is_some_and(|(_, _, s)| *s == Some(raw))
            || self
                .note_appearance_window
                .as_ref()
                .is_some_and(|(_, _, s, _)| *s == Some(raw))
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.wake_state.take_wake_pending();
        if self.handle_os_events(window, cx) {
            return;
        }
        self.poll_chrome_hover_from_cursor(window, cx);
        self.step_overlay_warmups();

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
            if let Some(ref mut b) = self.glance_backdrop_window
                && b.warmup_frames > 0
            {
                b.warmup_frames -= 1;
                if b.warmup_frames == 0 && b.cloaked {
                    set_window_cloaked(b.hwnd, false);
                    b.cloaked = false;
                }
            }

            if self.glance_warmup_frames > 0 {
                self.glance_warmup_frames -= 1;
                if self.glance_warmup_frames == 0 {
                    self.grid_anim_phase = GridAnimPhase::Opening {
                        started_at: Instant::now(),
                    };
                    self.enforce_glance_z_order(Some(self.glance_main_card_idx));
                    self.apply_glance_frame_positions(window, cx);
                }
            } else {
                match self.grid_anim_phase {
                    GridAnimPhase::Opening { started_at } => {
                        self.apply_glance_frame_positions(window, cx);
                        if started_at.elapsed().as_secs_f32()
                            >= GRID_FLYOUT_OPEN_SECS + GRID_FLYOUT_MAX_STAGGER_SECS
                        {
                            self.grid_anim_phase = GridAnimPhase::Idle;
                            if self.glance_needs_backdrop {
                                self.glance_needs_backdrop = false;
                                self.open_glance_backdrop_window(window, cx);
                            }
                            self.enforce_glance_z_order(self.current_glance_highlight_idx());
                            self.apply_glance_frame_positions(window, cx);
                        }
                    }
                    GridAnimPhase::Closing {
                        started_at,
                        focus_editor,
                        anchor_card_idx,
                        close_action,
                    } => {
                        self.apply_glance_frame_positions(window, cx);
                        if started_at.elapsed().as_secs_f32()
                            >= GRID_FLYOUT_CLOSE_SECS + GRID_FLYOUT_MAX_STAGGER_SECS
                        {
                            self.complete_grid_close_animation(
                                focus_editor,
                                anchor_card_idx,
                                close_action,
                                window,
                                cx,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }

        if self.glance_finalize_frames > 0 {
            self.glance_finalize_frames -= 1;
            if self.glance_finalize_frames == 0 {
                self.park_glance_cards_in_pool(cx);
                set_window_border_color(self.hwnd, None);
                if self.glance_pending_finalize_focus && !self.window_hidden {
                    show_window_to_front(self.hwnd, self.config.always_on_top);
                    self.editor.update(cx, |ed, cx| ed.focus(window, cx));
                }
                self.glance_pending_finalize_focus = false;
                self.pending_trim_frames = 3;
            }
        }

        self.prewarm_glance_pool_step(window, cx);

        if self.pending_trim_frames > 0 {
            self.pending_trim_frames -= 1;
            if self.pending_trim_frames == 0 {
                trim_process_working_set();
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
            || self.has_pending_glance_work()
            || self.glance_finalize_frames > 0
            || self.has_overlay_warmup()
            || self.toast.is_some()
            || self.nav_flash_until.is_some()
            || just_cloaked
        {
            cx.notify();
        }
    }

    fn is_resizing(&self) -> bool {
        self.resize_drag_edge.is_some()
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

    fn compute_centered_open_pos_px(config: &AppConfig, size_px: [i32; 2]) -> [i32; 2] {
        let work_rect = match config.open_monitor {
            OpenMonitor::MainMonitor => get_primary_monitor_work_area_px(),
            OpenMonitor::MouseMonitor => get_cursor_monitor_work_area_px(),
        };
        resolve_window_pos_in_work_area(None, size_px, work_rect)
    }

    fn should_auto_center(
        enabled: bool,
        delay_secs: u32,
        always_on_top: bool,
        hidden_elapsed: Option<Duration>,
    ) -> bool {
        enabled
            && !always_on_top
            && hidden_elapsed.is_some_and(|e| e >= Duration::from_secs(delay_secs as u64))
    }

    fn editor_logical_size(&self) -> [f32; 2] {
        self.config.window_size
    }

    fn desired_window_size(&self) -> [f32; 2] {
        match self.view_mode {
            ViewMode::Editor => self.editor_logical_size(),
            ViewMode::Grid => self.glance_card_size_logical,
        }
    }

    fn global_glass_style(&self) -> GlassStyle {
        self.config.global_glass_style(self.windows_is_light)
    }

    fn glass_style_for_note_file(&self, filename: Option<&str>) -> GlassStyle {
        self.config
            .effective_glass_style_for_note(filename, self.windows_is_light)
    }

    fn glass_style_for_card_idx(&self, card_idx: usize) -> GlassStyle {
        let filename = self
            .notes
            .notes
            .get(card_idx)
            .map(|n| n.filename.as_str());
        self.glass_style_for_note_file(filename)
    }

    fn current_glass_style(&self) -> GlassStyle {
        let active = self.notes.active_filename();
        self.glass_style_for_note_file(active.as_deref())
    }

    fn active_editor_font_and_size(&self) -> (String, f32) {
        let active = self.notes.active_filename();
        (
            self.config
                .effective_editor_font_for_note(active.as_deref())
                .to_string(),
            self.config
                .effective_editor_font_size_for_note(active.as_deref()),
        )
    }

    fn sync_child_styles(&mut self, cx: &mut Context<Self>) {
        let style = self.current_glass_style();
        let palette = style.palette();
        let (font_family, font_size) = self.active_editor_font_and_size();
        let hl = self.config.markdown_highlighting;
        let math = self.config.inline_math;
        let scroll_mod = self.config.keybinds.scroll_switch_modifier;

        self.editor.update(cx, |ed, cx| {
            ed.update_style(
                palette,
                font_family,
                font_size,
                hl,
                math,
                scroll_mod,
                cx,
            );
        });
        self.search_input.update(cx, |inp, cx| {
            inp.set_palette(palette, cx);
        });
        if self.view_mode == ViewMode::Grid {
            self.sync_all_glance_window_states(cx);
        }
    }

    fn ensure_dwm_synced(&mut self) {
        if self.config.glass_tint_preset == GlassTintPreset::System {
            self.windows_is_light = is_windows_light_theme();
        }
        let main_is_light = if self.view_mode == ViewMode::Grid {
            self.glass_style_for_card_idx(self.glance_main_card_idx)
                .is_light()
        } else {
            self.current_glass_style().is_light()
        };
        self.backdrop
            .sync(self.hwnd, BackgroundMode::FrostedGlass, main_is_light);
        if self.view_mode == ViewMode::Grid {
            let mut card_lights = Vec::with_capacity(self.glance_card_windows.len());
            for card in &self.glance_card_windows {
                let card_is_light = self
                    .notes
                    .notes
                    .get(card.card_idx)
                    .map(|n| {
                        self.config
                            .effective_glass_style_for_note(
                                Some(n.filename.as_str()),
                                self.windows_is_light,
                            )
                            .is_light()
                    })
                    .unwrap_or_else(|| self.global_glass_style().is_light());
                card_lights.push(card_is_light);
            }
            for (card, card_is_light) in self.glance_card_windows.iter_mut().zip(card_lights) {
                sync_window_blur(card.hwnd, BackgroundMode::FrostedGlass, card_is_light);
                card.synced_is_light = card_is_light;
            }
        }
    }

    fn sync_after_active_note_changed(&mut self, cx: &mut Context<Self>) {
        self.ensure_dwm_synced();
        self.sync_child_styles(cx);
        if self.view_mode == ViewMode::Editor
            && let Some(active_name) = self.notes.active_filename()
        {
            if let Some((_, _, _, ref mut target_name)) = self.note_appearance_window {
                *target_name = active_name;
                self.sync_note_appearance_window(cx);
            }
        }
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

    fn sync_active_note_content_from_editor(&mut self, new_text: &str, cx: &mut Context<Self>) {
        if let Some(note) = self.notes.active_note_mut() {
            note.content = new_text.to_string();
            note.dirty = true;
            self.notes_dirty_since = Some(Instant::now());
            self.notes_version = self.notes_version.wrapping_add(1);
            cx.notify();
        }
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

    fn glance_work_logical_size(&self) -> [f32; 2] {
        let ppp = self.glance_scale_factor.max(1.0);
        [
            ((self.glance_work_rect_px[2] - self.glance_work_rect_px[0]).max(1) as f32 / ppp)
                .round()
                .max(320.0),
            ((self.glance_work_rect_px[3] - self.glance_work_rect_px[1]).max(1) as f32 / ppp)
                .round()
                .max(240.0),
        ]
    }

    fn build_glance_card_state(&self, card_idx: usize) -> GlanceCardState {
        let is_closing = matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. });
        let is_hovered = !is_closing && self.grid_hovered_idx == Some(card_idx);
        let is_kb_selected =
            !is_closing && self.grid_keyboard_nav && card_idx == self.grid_selected_idx;
        let card_style = self.glass_style_for_card_idx(card_idx);
        let (card_font, card_font_size, kind) = if card_idx < self.notes.notes.len() {
            let note = &self.notes.notes[card_idx];
            let cached = self.grid_preview_cache.get(card_idx);
            let font = self
                .config
                .effective_editor_font_for_note(Some(&note.filename))
                .to_string();
            let font_size = self
                .config
                .effective_editor_font_size_for_note(Some(&note.filename));
            (
                font,
                font_size,
                GlanceCardKind::Note {
                    note_idx: card_idx,
                    rel_time: format_relative_time(note.modified_epoch),
                    is_active: card_idx == self.notes.active_idx,
                    is_empty: cached.map_or_else(|| note.content.trim().is_empty(), |c| c.is_empty),
                    words: cached.map_or(0, |c| c.words),
                    chars: cached.map_or(0, |c| c.chars),
                    lines: cached.map_or_else(Vec::new, |c| c.lines.clone()),
                },
            )
        } else {
            (
                self.config.editor_font.clone(),
                self.config.editor_font_size,
                GlanceCardKind::NewNote,
            )
        };

        GlanceCardState {
            card_idx,
            kind,
            glass_style: card_style,
            editor_font: card_font,
            editor_font_size: card_font_size,
            is_kb_selected,
            is_hovered,
        }
    }

    fn close_glance_backdrop_window(&mut self, cx: &mut App) {
        if let Some(entry) = self.glance_backdrop_window.take() {
            let _ = entry.handle.update(cx, |_, win, _| win.remove_window());
        }
    }

    fn destroy_glance_pool(&mut self, cx: &mut App) {
        self.glance_pool_card_size_px = None;
        self.glance_prewarm_ready = false;
        self.glance_last_prewarm_at = None;
        for entry in self.glance_pooled_windows.drain(..) {
            let _ = entry.handle.update(cx, |_, win, _| win.remove_window());
        }
    }

    fn park_glance_cards_in_pool(&mut self, cx: &mut App) {
        self.glance_needs_backdrop = false;
        self.close_glance_backdrop_window(cx);
        self.glance_pool_card_size_px = Some(self.glance_card_size_px);
        self.glance_prewarm_ready = false;
        self.glance_last_prewarm_at = None;
        for mut entry in self.glance_card_windows.drain(..) {
            set_window_border_color(entry.hwnd, None);
            set_window_cloaked(entry.hwnd, true);
            hide_window(entry.hwnd);
            entry.cloaked = true;
            entry.last_pos_px = None;
            self.glance_pooled_windows.push(entry);
        }
    }

    fn can_prewarm_glance_pool(&self) -> bool {
        !self.window_hidden
            && self.view_mode == ViewMode::Editor
            && self.startup_frames >= 5
            && self.uncloak_frames_remaining == 0
            && self.glance_finalize_frames == 0
            && self.slide_started_at.is_none()
            && !self.is_resizing()
            && self.settings_window.is_none()
            && self.note_appearance_window.is_none()
            && !self.glance_prewarm_ready
    }

    fn prewarm_glance_pool_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_prewarm_glance_pool() {
            return;
        }
        if self.shown_at.elapsed() < GLANCE_PREWARM_DELAY {
            return;
        }
        if self
            .glance_last_prewarm_at
            .is_some_and(|t| t.elapsed() < GLANCE_PREWARM_INTERVAL)
        {
            return;
        }

        let work_rect = get_monitor_work_area_for_hwnd(self.hwnd, self.last_observed_pos_px);
        let ppp = window.scale_factor().max(1.0);
        let work_w_l = ((work_rect[2] - work_rect[0]).max(1) as f32 / ppp)
            .round()
            .max(320.0);
        let work_h_l = ((work_rect[3] - work_rect[1]).max(1) as f32 / ppp)
            .round()
            .max(240.0);
        let total_cards = self.notes.notes.len() + 1;
        let layout = GridLayout::compute(work_w_l, work_h_l, self.editor_logical_size(), total_cards);
        let card_size_px = [
            (layout.card_w * ppp).round() as i32,
            (layout.card_h * ppp).round() as i32,
        ];
        if self
            .glance_pool_card_size_px
            .is_some_and(|sz| sz != card_size_px)
        {
            self.destroy_glance_pool(cx);
        }

        let style = self.global_glass_style();
        self.glance_card_size_logical = [layout.card_w, layout.card_h];
        self.ensure_grid_preview_cache();

        let scroll_y = layout.initial_scroll_y_for(self.notes.active_idx, work_h_l);
        let desired_pool = (0..total_cards)
            .filter(|&idx| idx != self.notes.active_idx)
            .filter(|&idx| {
                let y = layout.card_target_pos(idx)[1] - scroll_y;
                y + layout.card_h > 0.0 && y < work_h_l
            })
            .count()
            .min(MAX_GLANCE_PREWARM_POOL);

        if self.glance_pooled_windows.len() >= desired_pool {
            self.glance_prewarm_ready = true;
            self.glance_last_prewarm_at = None;
            if !self.glance_pooled_windows.is_empty() {
                self.pending_trim_frames = self.pending_trim_frames.max(3);
            }
            return;
        }

        let is_light = style.is_light();
        let always_on_top = self.config.always_on_top;
        let placeholder_state = self.build_glance_card_state(total_cards.saturating_sub(1));
        let main_entity = cx.entity().clone();
        let main_win = window.window_handle();
        let opts = glass_window_options(
            "Rapid Notes Card",
            size(px(layout.card_w), px(layout.card_h)),
            false,
        );

        let mut created_hwnd = None;
        let mut created_entity = None;
        if let Ok(handle) = cx.open_window(opts, |win, cx| {
            let c_hwnd = extract_hwnd(win);
            created_hwnd = c_hwnd;
            configure_tray_only_window(c_hwnd);
            set_window_always_on_top(c_hwnd, always_on_top);
            sync_window_blur(c_hwnd, BackgroundMode::FrostedGlass, is_light);
            set_window_cloaked(c_hwnd, true);
            hide_window(c_hwnd);

            let main_entity = main_entity.clone();
            let main_win = main_win;
            let view = cx.new(|cx| {
                GlanceCardWindowView::new(
                    placeholder_state,
                    TOP_BAR_HEIGHT,
                    BOTTOM_BAR_HEIGHT,
                    move |action, cx| {
                        let main_entity = main_entity.clone();
                        let main_win = main_win;
                        cx.defer(move |cx| {
                            let _ = main_win.update(cx, |_, win, cx| {
                                main_entity.update(cx, |app, cx| {
                                    app.handle_glance_action(action, win, cx);
                                });
                            });
                        });
                    },
                    cx,
                )
            });
            created_entity = Some(view.downgrade());
            view
        }) && let Some(entity) = created_entity
        {
            self.glance_pooled_windows.push(GlanceCardWindowEntry {
                card_idx: usize::MAX,
                handle,
                entity,
                hwnd: created_hwnd,
                cloaked: true,
                last_pos_px: None,
                synced_is_light: is_light,
                synced_always_on_top: always_on_top,
            });
            self.glance_pool_card_size_px = Some(card_size_px);
            self.glance_last_prewarm_at = Some(Instant::now());
            if self.glance_pooled_windows.len() >= desired_pool {
                self.glance_prewarm_ready = true;
                self.pending_trim_frames = self.pending_trim_frames.max(3);
            }
        }
    }

    fn close_all_glance_windows(&mut self, cx: &mut App) {
        self.glance_needs_backdrop = false;
        self.close_glance_backdrop_window(cx);
        for entry in self.glance_card_windows.drain(..) {
            let _ = entry.handle.update(cx, |_, win, _| win.remove_window());
        }
        self.destroy_glance_pool(cx);
    }

    fn open_glance_backdrop_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_glance_backdrop_window(cx);
        let mon_rect = self.glance_monitor_rect_px;
        let mon_size_px = [
            (mon_rect[2] - mon_rect[0]).max(1),
            (mon_rect[3] - mon_rect[1]).max(1),
        ];
        let ppp = self.glance_scale_factor.max(1.0);
        let mon_w_l = ((mon_size_px[0] as f32) / ppp).round().max(320.0);
        let mon_h_l = ((mon_size_px[1] as f32) / ppp).round().max(240.0);
        let [work_w_l, work_h_l] = self.glance_work_logical_size();
        let is_light = self.current_glass_style().is_light();
        let layout = GridLayout::compute(
            work_w_l,
            work_h_l,
            self.editor_logical_size(),
            self.notes.notes.len() + 1,
        );
        let show_sb = layout.max_scroll_y > 0.0;
        let scroll_ratio = if show_sb {
            (self.grid_scroll_y / layout.max_scroll_y).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let thumb_fraction = (work_h_l / layout.content_h.max(1.0)).clamp(0.05, 1.0);

        let main_entity = cx.entity().clone();
        let main_win = window.window_handle();
        let opts = glass_window_options(
            "Rapid Notes Glance Backdrop",
            size(px(mon_w_l), px(mon_h_l)),
            false,
        );

        let mut created_hwnd = None;
        let mut created_entity = None;
        if let Ok(handle) = cx.open_window(opts, |win, cx| {
            let b_hwnd = extract_hwnd(win);
            created_hwnd = b_hwnd;
            configure_tray_only_window(b_hwnd);
            set_window_always_on_top(b_hwnd, self.config.always_on_top);
            sync_window_blur(b_hwnd, BackgroundMode::Transparent, is_light);
            set_window_cloaked(b_hwnd, true);
            position_window_px_no_activate(b_hwnd, [mon_rect[0], mon_rect[1]], mon_size_px);
            wake_cloaked_window(b_hwnd);

            let main_entity = main_entity.clone();
            let main_win = main_win;
            let view = cx.new(|cx| {
                GlanceBackdropView::new(
                    is_light,
                    show_sb,
                    scroll_ratio,
                    thumb_fraction,
                    move |action, cx| {
                        let main_entity = main_entity.clone();
                        let main_win = main_win;
                        cx.defer(move |cx| {
                            let _ = main_win.update(cx, |_, win, cx| {
                                main_entity.update(cx, |app, cx| {
                                    app.handle_glance_action(action, win, cx);
                                });
                            });
                        });
                    },
                    cx,
                )
            });
            created_entity = Some(view.downgrade());
            view
        }) && let Some(entity) = created_entity
        {
            self.glance_backdrop_window = Some(GlanceBackdropWindowEntry {
                handle,
                entity,
                hwnd: created_hwnd,
                warmup_frames: 1,
                cloaked: true,
            });
        }
    }

    fn spawn_glance_card_window(
        &mut self,
        card_idx: usize,
        initial_pos_px: [i32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.glance_card_windows.iter().any(|c| c.card_idx == card_idx) {
            return false;
        }
        let state = self.build_glance_card_state(card_idx);
        let [card_w, card_h] = self.glance_card_size_logical;
        let size_px = self.glance_card_size_px;
        let is_light = state.glass_style.is_light();

        if self.glance_pool_card_size_px == Some(size_px)
            && let Some(mut pooled) = self.glance_pooled_windows.pop()
        {
            pooled.card_idx = card_idx;
            pooled.cloaked = true;
            pooled.last_pos_px = Some(initial_pos_px);
            if pooled.synced_always_on_top != self.config.always_on_top {
                set_window_always_on_top(pooled.hwnd, self.config.always_on_top);
                pooled.synced_always_on_top = self.config.always_on_top;
            }
            if pooled.synced_is_light != is_light {
                sync_window_blur(pooled.hwnd, BackgroundMode::FrostedGlass, is_light);
                pooled.synced_is_light = is_light;
            }
            set_window_border_color(pooled.hwnd, None);
            set_window_cloaked(pooled.hwnd, true);
            position_window_px_no_activate(pooled.hwnd, initial_pos_px, size_px);
            wake_cloaked_window(pooled.hwnd);
            let ent = pooled.entity.clone();
            cx.defer(move |cx| {
                let _ = ent.update(cx, |view, cx| {
                    view.sync_state(state, cx);
                });
            });
            self.glance_card_windows.push(pooled);
            return false;
        }

        let main_entity = cx.entity().clone();
        let main_win = window.window_handle();
        let opts = glass_window_options("Rapid Notes Card", size(px(card_w), px(card_h)), false);

        let mut created_hwnd = None;
        let mut created_entity = None;
        if let Ok(handle) = cx.open_window(opts, |win, cx| {
            let c_hwnd = extract_hwnd(win);
            created_hwnd = c_hwnd;
            configure_tray_only_window(c_hwnd);
            set_window_always_on_top(c_hwnd, self.config.always_on_top);
            sync_window_blur(c_hwnd, BackgroundMode::FrostedGlass, is_light);
            set_window_cloaked(c_hwnd, true);
            position_window_px_no_activate(c_hwnd, initial_pos_px, size_px);
            wake_cloaked_window(c_hwnd);

            let main_entity = main_entity.clone();
            let main_win = main_win;
            let view = cx.new(|cx| {
                GlanceCardWindowView::new(
                    state,
                    TOP_BAR_HEIGHT,
                    BOTTOM_BAR_HEIGHT,
                    move |action, cx| {
                        let main_entity = main_entity.clone();
                        let main_win = main_win;
                        cx.defer(move |cx| {
                            let _ = main_win.update(cx, |_, win, cx| {
                                main_entity.update(cx, |app, cx| {
                                    app.handle_glance_action(action, win, cx);
                                });
                            });
                        });
                    },
                    cx,
                )
            });
            created_entity = Some(view.downgrade());
            view
        }) && let Some(entity) = created_entity
        {
            self.glance_card_windows.push(GlanceCardWindowEntry {
                card_idx,
                handle,
                entity,
                hwnd: created_hwnd,
                cloaked: true,
                last_pos_px: Some(initial_pos_px),
                synced_is_light: is_light,
                synced_always_on_top: self.config.always_on_top,
            });
            return true;
        }
        false
    }

    fn sync_glance_backdrop_scrollbar(&self, layout: &GridLayout, work_h_l: f32, cx: &mut App) {
        if let Some(ref b) = self.glance_backdrop_window {
            let is_light = self.global_glass_style().is_light();
            let show_sb = layout.max_scroll_y > 0.0
                && !matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. });
            let ratio = if layout.max_scroll_y > 0.0 {
                (self.grid_scroll_y / layout.max_scroll_y).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let thumb_fraction = (work_h_l / layout.content_h.max(1.0)).clamp(0.05, 1.0);
            let b_entity = b.entity.clone();
            cx.defer(move |cx| {
                let _ = b_entity.update(cx, |view, cx| {
                    view.sync_scrollbar(is_light, show_sb, ratio, thumb_fraction, cx);
                });
            });
        }
    }

    fn sync_all_glance_window_states(&mut self, cx: &mut Context<Self>) {
        self.ensure_grid_preview_cache();

        let card_indices: Vec<usize> = self.glance_card_windows.iter().map(|e| e.card_idx).collect();
        let states: Vec<GlanceCardState> = card_indices
            .into_iter()
            .map(|idx| self.build_glance_card_state(idx))
            .collect();

        for (entry, state) in self.glance_card_windows.iter_mut().zip(states) {
            let card_is_light = state.glass_style.is_light();
            if entry.synced_is_light != card_is_light {
                sync_window_blur(entry.hwnd, BackgroundMode::FrostedGlass, card_is_light);
                entry.synced_is_light = card_is_light;
            }
            let ent = entry.entity.clone();
            cx.defer(move |cx| {
                let _ = ent.update(cx, |view, cx| {
                    view.sync_state(state, cx);
                });
            });
        }
        let [work_w_l, work_h_l] = self.glance_work_logical_size();
        let layout = GridLayout::compute(
            work_w_l,
            work_h_l,
            self.editor_logical_size(),
            self.notes.notes.len() + 1,
        );
        self.sync_glance_backdrop_scrollbar(&layout, work_h_l, cx);
    }

    fn current_glance_highlight_idx(&self) -> Option<usize> {
        if matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. }) {
            return None;
        }
        self.grid_hovered_idx
            .or_else(|| self.grid_keyboard_nav.then_some(self.grid_selected_idx))
    }

    fn sync_glance_card_border_colors(&self) {
        let highlight = self.current_glance_highlight_idx();
        let main_accent = self
            .glass_style_for_card_idx(self.glance_main_card_idx)
            .palette()
            .accent_rgb();
        set_window_border_color(
            self.hwnd,
            (highlight == Some(self.glance_main_card_idx)).then_some(main_accent),
        );
        for card in &self.glance_card_windows {
            let accent_rgb = self
                .glass_style_for_card_idx(card.card_idx)
                .palette()
                .accent_rgb();
            set_window_border_color(
                card.hwnd,
                (highlight == Some(card.card_idx)).then_some(accent_rgb),
            );
        }
    }

    fn sync_glance_cards_by_indices(&mut self, indices: &[usize], cx: &mut Context<Self>) {
        if indices.is_empty() {
            return;
        }
        self.ensure_grid_preview_cache();

        let matched: Vec<(usize, GlanceCardState)> = self
            .glance_card_windows
            .iter()
            .enumerate()
            .filter(|(_, entry)| indices.contains(&entry.card_idx))
            .map(|(i, entry)| (i, self.build_glance_card_state(entry.card_idx)))
            .collect();

        for (i, state) in matched {
            let entry = &mut self.glance_card_windows[i];
            let card_is_light = state.glass_style.is_light();
            if entry.synced_is_light != card_is_light {
                sync_window_blur(entry.hwnd, BackgroundMode::FrostedGlass, card_is_light);
                entry.synced_is_light = card_is_light;
            }
            let ent = entry.entity.clone();
            cx.defer(move |cx| {
                let _ = ent.update(cx, |view, cx| {
                    view.sync_state(state, cx);
                });
            });
        }
    }

    fn enforce_glance_z_order(&self, top_card_idx: Option<usize>) {
        let mut cards: Vec<(usize, isize)> = Vec::with_capacity(self.glance_card_windows.len() + 1);
        if let Some(h) = self.hwnd {
            cards.push((self.glance_main_card_idx, h));
        }
        for c in &self.glance_card_windows {
            if let Some(h) = c.hwnd {
                cards.push((c.card_idx, h));
            }
        }
        // Higher card_idx (lower rows) above upper rows so downward DWM shadows fall behind lower rows.
        cards.sort_by(|a, b| b.0.cmp(&a.0));

        let mut ordered = Vec::with_capacity(cards.len() + 3);
        if let Some((_, _, Some(h), _)) = self.note_appearance_window {
            ordered.push(h);
        }
        if let Some((_, _, Some(h))) = self.settings_window {
            ordered.push(h);
        }
        if let Some(top_idx) = top_card_idx
            && let Some((_, h)) = cards.iter().find(|&&(idx, _)| idx == top_idx)
        {
            ordered.push(*h);
        }
        for (idx, h) in cards {
            if Some(idx) != top_card_idx {
                ordered.push(h);
            }
        }
        if let Some(ref b) = self.glance_backdrop_window
            && let Some(h) = b.hwnd
        {
            ordered.push(h);
        }

        stack_windows_z_order(&ordered, self.config.always_on_top);
    }

    fn apply_glance_frame_positions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let total_cards = self.notes.notes.len() + 1;
        let [work_w_l, work_h_l] = self.glance_work_logical_size();
        let layout = GridLayout::compute(work_w_l, work_h_l, self.editor_logical_size(), total_cards);
        self.grid_scroll_y = self.grid_scroll_y.clamp(0.0, layout.max_scroll_y);

        let (elapsed_secs, anchor_idx) = match self.grid_anim_phase {
            GridAnimPhase::PendingOpen => (0.0, self.glance_main_card_idx.min(total_cards - 1)),
            GridAnimPhase::Opening { started_at } => (
                started_at.elapsed().as_secs_f32(),
                self.glance_main_card_idx.min(total_cards - 1),
            ),
            GridAnimPhase::Idle => (0.0, self.glance_main_card_idx.min(total_cards - 1)),
            GridAnimPhase::Closing {
                started_at,
                anchor_card_idx,
                ..
            } => (
                started_at.elapsed().as_secs_f32(),
                anchor_card_idx.min(total_cards - 1),
            ),
        };

        let ppp = self.glance_scale_factor.max(1.0);
        let work_left = self.glance_work_rect_px[0];
        let work_top = self.glance_work_rect_px[1];
        let work_bottom = self.glance_work_rect_px[3];
        let card_h_px = self.glance_card_size_px[1];

        if matches!(self.grid_anim_phase, GridAnimPhase::Idle) {
            let mut spawned_any = false;
            for card_idx in 0..total_cards {
                if card_idx == self.glance_main_card_idx
                    || self
                        .glance_card_windows
                        .iter()
                        .any(|c| c.card_idx == card_idx)
                {
                    continue;
                }
                let target_canvas = layout.card_target_pos(card_idx);
                let y_l = target_canvas[1] - self.grid_scroll_y;
                let y_px = work_top + (y_l * ppp).round() as i32;
                let on_screen = y_px + card_h_px > work_top && y_px < work_bottom;
                if on_screen {
                    let x_px = work_left + (target_canvas[0] * ppp).round() as i32;
                    let _ = self.spawn_glance_card_window(card_idx, [x_px, y_px], window, cx);
                    spawned_any = true;
                }
            }
            if spawned_any {
                self.sync_glance_card_border_colors();
                self.enforce_glance_z_order(self.current_glance_highlight_idx());
            }
        }

        let mut moves: Vec<(isize, [i32; 2])> = Vec::with_capacity(self.glance_card_windows.len() + 1);

        {
            let target_canvas = layout.card_target_pos(self.glance_main_card_idx.min(total_cards - 1));
            let target_vp = [target_canvas[0], target_canvas[1] - self.grid_scroll_y];
            let ([x_l, y_l], _) = compute_grid_card_motion(
                self.grid_anim_phase,
                elapsed_secs,
                self.glance_main_card_idx,
                anchor_idx,
                self.grid_origin_logical,
                target_vp,
            );
            let pos_px = [
                work_left + (x_l * ppp).round() as i32,
                work_top + (y_l * ppp).round() as i32,
            ];
            if let Some(h) = self.hwnd {
                moves.push((h, pos_px));
            }
        }

        for entry in &mut self.glance_card_windows {
            if entry.card_idx >= total_cards {
                if !entry.cloaked {
                    set_window_cloaked(entry.hwnd, true);
                    entry.cloaked = true;
                }
                continue;
            }
            let target_canvas = layout.card_target_pos(entry.card_idx);
            let target_vp = [target_canvas[0], target_canvas[1] - self.grid_scroll_y];
            let ([x_l, y_l], alpha) = compute_grid_card_motion(
                self.grid_anim_phase,
                elapsed_secs,
                entry.card_idx,
                anchor_idx,
                self.grid_origin_logical,
                target_vp,
            );
            let pos_px = [
                work_left + (x_l * ppp).round() as i32,
                work_top + (y_l * ppp).round() as i32,
            ];
            let on_screen = pos_px[1] + card_h_px > work_top && pos_px[1] < work_bottom;
            let should_show =
                !matches!(self.grid_anim_phase, GridAnimPhase::PendingOpen)
                    && (entry.card_idx == anchor_idx || (alpha > 0.05 && on_screen));

            if should_show {
                if entry.last_pos_px != Some(pos_px) {
                    if let Some(h) = entry.hwnd {
                        moves.push((h, pos_px));
                    }
                    entry.last_pos_px = Some(pos_px);
                }
                if entry.cloaked {
                    set_window_cloaked(entry.hwnd, false);
                    entry.cloaked = false;
                }
            } else if !entry.cloaked {
                set_window_cloaked(entry.hwnd, true);
                entry.cloaked = true;
            }
        }

        batch_move_windows_px(&moves);
        self.sync_glance_backdrop_scrollbar(&layout, work_h_l, cx);
    }

    fn hide_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_dirty_notes_and_config();

        if self.view_mode == ViewMode::Grid || !self.glance_card_windows.is_empty() || self.glance_backdrop_window.is_some() {
            self.close_all_glance_windows(cx);
            set_window_border_color(self.hwnd, None);
            self.view_mode = ViewMode::Editor;
            self.grid_anim_phase = GridAnimPhase::Idle;
            self.grid_hovered_idx = None;
            self.grid_keyboard_nav = false;
            self.grid_scroll_y = 0.0;
            self.glance_warmup_frames = 0;
            self.glance_needs_backdrop = false;
            self.glance_finalize_frames = 0;
            self.glance_pending_finalize_focus = false;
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

        self.destroy_glance_pool(cx);
        self.hide_all_editor_overlays();
        self.startup_hide_after_warmup = false;
        self.uncloak_frames_remaining = 0;
        self.cloak_started_this_frame = false;
        self.pending_cloak_rect_px = None;
        self.window_hidden = true;
        self.hidden_at = Some(Instant::now());
        self.top_hovered = false;
        self.bottom_hovered = false;
        self.clear_all_chrome_overlay_backdrops();
        self.had_focus_since_show = false;
        self.foreground_at_summon = None;
        self.focus_retry_remaining = 0;
        self.wake_state.set_hidden(true);
        hide_window(self.hwnd);
        set_window_cloaked(self.hwnd, false);
        trim_process_working_set();
        cx.notify();
    }

    fn show_and_focus_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_hidden = self.window_hidden;
        if self.view_mode == ViewMode::Grid || !self.glance_card_windows.is_empty() || self.glance_backdrop_window.is_some() {
            self.close_all_glance_windows(cx);
            set_window_border_color(self.hwnd, None);
            self.view_mode = ViewMode::Editor;
            self.grid_anim_phase = GridAnimPhase::Idle;
            self.grid_hovered_idx = None;
            self.grid_keyboard_nav = false;
            self.grid_scroll_y = 0.0;
            self.glance_warmup_frames = 0;
            self.glance_needs_backdrop = false;
            self.glance_finalize_frames = 0;
            self.glance_pending_finalize_focus = false;
            self.backdrop.invalidate();
        }
        self.glance_prewarm_ready = false;
        self.glance_last_prewarm_at = None;
        self.startup_hide_after_warmup = false;
        self.window_hidden = false;
        let auto_center = Self::should_auto_center(
            self.config.auto_center_enabled,
            self.config.auto_center_delay_secs,
            self.config.always_on_top,
            self.hidden_at.map(|t| t.elapsed()),
        );
        self.hidden_at = None;
        self.shown_at = Instant::now();
        self.wake_state.set_hidden(false);

        let editor_size = self.editor_logical_size();
        let ppp = window.scale_factor().max(1.0);
        let size_px = [
            (editor_size[0] * ppp).round() as i32,
            (editor_size[1] * ppp).round() as i32,
        ];
        let pos_px = if auto_center {
            let centered = Self::compute_centered_open_pos_px(&self.config, size_px);
            self.config.window_pos = Some([centered[0] as f32, centered[1] as f32]);
            let _ = self.config.save();
            centered
        } else {
            Self::compute_open_pos_px(&self.config, size_px)
        };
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
            && get_foreground_hwnd().is_some_and(|fg| self.owns_hwnd(fg))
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
                self.glance_needs_backdrop = false;
                if self.glance_backdrop_window.is_none() {
                    self.open_glance_backdrop_window(window, cx);
                }
                self.sync_glance_card_border_colors();
                self.enforce_glance_z_order(self.current_glance_highlight_idx());
                self.apply_glance_frame_positions(window, cx);
                cx.notify();
            }
            return;
        }
        self.top_hovered = false;
        self.bottom_hovered = false;
        self.clear_all_chrome_overlay_backdrops();
        self.hide_all_editor_overlays();
        self.close_glance_backdrop_window(cx);
        for mut entry in self.glance_card_windows.drain(..) {
            set_window_border_color(entry.hwnd, None);
            set_window_cloaked(entry.hwnd, true);
            hide_window(entry.hwnd);
            entry.cloaked = true;
            entry.last_pos_px = None;
            self.glance_pooled_windows.push(entry);
        }
        self.notes.save_all_dirty();
        self.saved_editor_pos_px = get_window_pos_px(self.hwnd).or(self.last_observed_pos_px);
        let work_rect = get_monitor_work_area_for_hwnd(self.hwnd, self.saved_editor_pos_px);
        let mon_rect = get_monitor_full_rect_for_hwnd(self.hwnd, self.saved_editor_pos_px);
        let ppp = window.scale_factor().max(1.0);

        let work_w_l = ((work_rect[2] - work_rect[0]).max(1) as f32 / ppp)
            .round()
            .max(320.0);
        let work_h_l = ((work_rect[3] - work_rect[1]).max(1) as f32 / ppp)
            .round()
            .max(240.0);

        let editor_size = self.editor_logical_size();
        let total_cards = self.notes.notes.len() + 1;
        let layout = GridLayout::compute(work_w_l, work_h_l, editor_size, total_cards);

        let card_size_px = [
            (layout.card_w * ppp).round() as i32,
            (layout.card_h * ppp).round() as i32,
        ];
        if self.glance_pool_card_size_px != Some(card_size_px) {
            self.destroy_glance_pool(cx);
        }

        let editor_pos_px = self
            .saved_editor_pos_px
            .unwrap_or_else(|| resolve_window_pos_in_work_area(None, card_size_px, work_rect));
        let origin_x = ((editor_pos_px[0] - work_rect[0]) as f32 / ppp)
            .clamp(0.0, (work_w_l - layout.card_w).max(0.0));
        let origin_y = ((editor_pos_px[1] - work_rect[1]) as f32 / ppp)
            .clamp(0.0, (work_h_l - layout.card_h).max(0.0));
        let origin_px = [
            work_rect[0] + (origin_x * ppp).round() as i32,
            work_rect[1] + (origin_y * ppp).round() as i32,
        ];

        self.view_mode = ViewMode::Grid;
        self.glance_main_card_idx = self.notes.active_idx;
        self.glance_work_rect_px = work_rect;
        self.glance_monitor_rect_px = mon_rect;
        self.glance_scale_factor = ppp;
        self.glance_origin_px = origin_px;
        self.glance_card_size_logical = [layout.card_w, layout.card_h];
        self.glance_card_size_px = card_size_px;
        self.grid_origin_logical = [origin_x, origin_y];
        self.grid_selected_idx = self.notes.active_idx;
        self.grid_hovered_idx = None;
        self.grid_keyboard_nav = false;
        self.grid_scroll_y = layout.initial_scroll_y_for(self.notes.active_idx, work_h_l);
        self.grid_anim_phase = GridAnimPhase::PendingOpen;
        self.glance_needs_backdrop = true;
        self.glance_finalize_frames = 0;
        self.glance_pending_finalize_focus = false;
        self.search_open = false;
        self.search_input.update(cx, |i, cx| i.set_text("", cx));
        self.pos_dirty_since = None;

        self.ensure_grid_preview_cache();

        let mut created_new = false;
        for card_idx in 0..total_cards {
            if card_idx == self.glance_main_card_idx {
                continue;
            }
            let target_y = layout.card_target_pos(card_idx)[1] - self.grid_scroll_y;
            if target_y + layout.card_h > 0.0 && target_y < work_h_l {
                created_new |= self.spawn_glance_card_window(card_idx, origin_px, window, cx);
            }
        }
        self.glance_warmup_frames = if created_new { 2 } else { 1 };
        self.sync_glance_card_border_colors();
        self.enforce_glance_z_order(Some(self.glance_main_card_idx));
        self.ensure_window_size_synced(window);

        self.wake_state.wake();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn begin_exit_grid_mode(
        &mut self,
        focus_editor: bool,
        anchor_card_idx: usize,
        close_action: GridCloseAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Grid
            || matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. })
        {
            return;
        }
        self.glance_needs_backdrop = false;
        self.close_glance_backdrop_window(cx);
        set_window_border_color(self.hwnd, None);
        for card in &self.glance_card_windows {
            set_window_border_color(card.hwnd, None);
        }
        if self.glance_warmup_frames > 0 || self.uncloak_frames_remaining > 0 {
            self.complete_grid_close_animation(
                focus_editor,
                anchor_card_idx,
                close_action,
                window,
                cx,
            );
            return;
        }

        let total_cards = self.notes.notes.len() + 1;
        let anchor_idx = anchor_card_idx.min(total_cards - 1);
        if anchor_idx != self.glance_main_card_idx {
            let [work_w_l, work_h_l] = self.glance_work_logical_size();
            let layout =
                GridLayout::compute(work_w_l, work_h_l, self.editor_logical_size(), total_cards);
            let target_canvas = layout.card_target_pos(anchor_idx);
            let ppp = self.glance_scale_factor.max(1.0);
            let pos_px = [
                self.glance_work_rect_px[0] + (target_canvas[0] * ppp).round() as i32,
                self.glance_work_rect_px[1]
                    + ((target_canvas[1] - self.grid_scroll_y) * ppp).round() as i32,
            ];
            let _ = self.spawn_glance_card_window(anchor_idx, pos_px, window, cx);
            if let Some(entry) = self
                .glance_card_windows
                .iter_mut()
                .find(|c| c.card_idx == anchor_idx)
            {
                if entry.cloaked {
                    set_window_cloaked(entry.hwnd, false);
                    entry.cloaked = false;
                }
            }
        }
        self.enforce_glance_z_order(Some(anchor_idx));

        self.grid_anim_phase = GridAnimPhase::Closing {
            started_at: Instant::now(),
            focus_editor,
            anchor_card_idx: anchor_idx,
            close_action,
        };
        self.sync_all_glance_window_states(cx);
        self.wake_state.wake();
        cx.notify();
    }

    fn apply_grid_close_action(
        &mut self,
        close_action: GridCloseAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match close_action {
            GridCloseAction::KeepActive => {}
            GridCloseAction::SelectNote(idx) => {
                if self.notes.switch_to(idx, self.config.auto_delete_empty) {
                    self.notes_version = self.notes_version.wrapping_add(1);
                    self.sync_config_note_metadata();
                    let _ = self.config.save();
                    let text = self
                        .notes
                        .active_note()
                        .map(|n| n.content.clone())
                        .unwrap_or_default();
                    self.editor.update(cx, |ed, cx| {
                        ed.set_content(text, true, cx);
                    });
                    self.sync_after_active_note_changed(cx);
                }
            }
            GridCloseAction::CreateNewNote => {
                self.notes.create_note();
                if let Some(name) = self.notes.active_filename() {
                    self.config.note_themes.remove(&name);
                }
                self.notes_version = self.notes_version.wrapping_add(1);
                self.sync_config_note_metadata();
                let _ = self.config.save();
                let text = self
                    .notes
                    .active_note()
                    .map(|n| n.content.clone())
                    .unwrap_or_default();
                self.editor.update(cx, |ed, cx| {
                    ed.set_content(text, true, cx);
                });
                self.sync_after_active_note_changed(cx);
                self.show_toast("New note created");
            }
        }
    }

    fn complete_grid_close_animation(
        &mut self,
        focus_editor: bool,
        anchor_card_idx: usize,
        close_action: GridCloseAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Grid {
            return;
        }

        self.apply_grid_close_action(close_action, window, cx);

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

        self.close_glance_backdrop_window(cx);
        let cover_idx = self
            .glance_card_windows
            .iter()
            .position(|c| c.card_idx == anchor_card_idx && !c.cloaked);

        self.view_mode = ViewMode::Editor;
        self.grid_anim_phase = GridAnimPhase::Idle;
        self.grid_hovered_idx = None;
        self.grid_keyboard_nav = false;
        self.grid_scroll_y = 0.0;
        self.glance_warmup_frames = 0;
        self.glance_needs_backdrop = false;
        self.grid_selected_idx = self.notes.active_idx;
        self.search_open = false;
        self.search_input.update(cx, |i, cx| i.set_text("", cx));
        self.last_observed_pos_px = Some(restored_px);
        self.pos_dirty_since = None;
        self.slide_started_at = None;
        set_window_border_color(self.hwnd, None);

        if let Some(pos) = cover_idx {
            let cover = self.glance_card_windows.swap_remove(pos);
            let extra_entries: Vec<_> = self.glance_card_windows.drain(..).collect();
            self.glance_card_windows.push(cover);
            for mut extra in extra_entries {
                set_window_border_color(extra.hwnd, None);
                set_window_cloaked(extra.hwnd, true);
                hide_window(extra.hwnd);
                extra.cloaked = true;
                extra.last_pos_px = None;
                self.glance_pooled_windows.push(extra);
            }
            self.glance_pool_card_size_px = Some(self.glance_card_size_px);
            self.glance_prewarm_ready = false;
            self.glance_last_prewarm_at = None;

            if let Some(cover_hwnd) = self.glance_card_windows[0].hwnd {
                position_window_px_no_activate(
                    Some(cover_hwnd),
                    restored_px,
                    self.glance_card_size_px,
                );
                if self.last_applied_size != Some((editor_size, size_px)) {
                    window.resize(size(px(editor_size[0]), px(editor_size[1])));
                    self.last_applied_size = Some((editor_size, size_px));
                }
                position_window_px_no_activate(self.hwnd, restored_px, size_px);
                set_window_cloaked(self.hwnd, false);
                if let Some(main_hwnd) = self.hwnd {
                    stack_windows_z_order(
                        &[cover_hwnd, main_hwnd],
                        self.config.always_on_top,
                    );
                }
            }
            self.backdrop.invalidate();
            self.ensure_dwm_synced();
            self.glance_finalize_frames = 2;
            self.glance_pending_finalize_focus = focus_editor;
            self.wake_state.wake();
            cx.notify();
        } else {
            self.park_glance_cards_in_pool(cx);
            if self.last_applied_size != Some((editor_size, size_px)) {
                window.resize(size(px(editor_size[0]), px(editor_size[1])));
                self.last_applied_size = Some((editor_size, size_px));
            }
            position_window_px_no_activate(self.hwnd, restored_px, size_px);
            set_window_cloaked(self.hwnd, false);
            self.backdrop.invalidate();
            self.ensure_dwm_synced();
            if focus_editor {
                show_window_to_front(self.hwnd, self.config.always_on_top);
                self.editor.update(cx, |ed, cx| ed.focus(window, cx));
            }
            self.pending_trim_frames = 3;
            cx.notify();
        }
    }

    fn finish_exit_grid_mode_immediate(
        &mut self,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Grid {
            return;
        }
        self.close_all_glance_windows(cx);
        set_window_border_color(self.hwnd, None);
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
        self.grid_anim_phase = GridAnimPhase::Idle;
        self.grid_hovered_idx = None;
        self.grid_keyboard_nav = false;
        self.grid_scroll_y = 0.0;
        self.glance_warmup_frames = 0;
        self.glance_needs_backdrop = false;
        self.glance_finalize_frames = 0;
        self.glance_pending_finalize_focus = false;
        self.search_open = false;
        self.search_input.update(cx, |i, cx| i.set_text("", cx));
        self.last_observed_pos_px = Some(restored_px);
        self.pos_dirty_since = None;

        self.apply_viewport_geometry_cloaked(window, editor_size, restored_px, size_px);
        if focus_editor {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        self.pending_trim_frames = 3;
        cx.notify();
    }

    fn set_always_on_top(&mut self, enabled: bool) {
        self.config.always_on_top = enabled;
        self.wake_state.set_always_on_top(enabled);
        set_window_always_on_top(self.hwnd, enabled);
        for card in &mut self.glance_card_windows {
            set_window_always_on_top(card.hwnd, enabled);
            card.synced_always_on_top = enabled;
        }
        for card in &mut self.glance_pooled_windows {
            set_window_always_on_top(card.hwnd, enabled);
            card.synced_always_on_top = enabled;
        }
        if let Some(ref b) = self.glance_backdrop_window {
            set_window_always_on_top(b.hwnd, enabled);
        }
        if let Some(ref mut ov) = self.context_menu_overlay {
            set_window_always_on_top(ov.hwnd, enabled);
            ov.synced_always_on_top = enabled;
        }
        self.backdrop.invalidate();
        self.ensure_dwm_synced();
        self.tray_controller.sync_always_on_top(enabled);
        let _ = self.config.save();
    }

    fn center_window_on_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_mode == ViewMode::Grid {
            self.finish_exit_grid_mode_immediate(false, window, cx);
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
            glass_style: self
                .global_glass_style()
                .with_pattern(GlassBackgroundPattern::None),
            global_hotkey_feedback: self.global_hotkey_feedback.clone(),
            in_app_keybind_feedback: self.in_app_keybind_feedback.clone(),
            active_tab: self.active_settings_tab,
            recording_target: self.recording_target,
        }
    }

    fn make_note_appearance_shared_state(&self, filename: &str) -> NoteAppearanceSharedState {
        let note_label = self
            .notes
            .notes
            .iter()
            .position(|n| n.filename == filename)
            .map(|i| format!("Note {}", i + 1))
            .unwrap_or_else(|| filename.to_string());
        let note_override = self
            .config
            .note_theme(filename)
            .cloned()
            .unwrap_or_default();
        let window_glass_style = self
            .global_glass_style()
            .with_pattern(GlassBackgroundPattern::None);
        let effective_glass_style = self.glass_style_for_note_file(Some(filename));
        let effective_font = self
            .config
            .effective_editor_font_for_note(Some(filename))
            .to_string();
        let effective_font_size = self
            .config
            .effective_editor_font_size_for_note(Some(filename));
        NoteAppearanceSharedState {
            note_label,
            note_override,
            window_glass_style,
            effective_glass_style,
            effective_font,
            effective_font_size,
        }
    }

    fn sync_note_appearance_window(&mut self, cx: &mut App) {
        let Some((handle, entity, s_hwnd, target_filename)) = &self.note_appearance_window else {
            return;
        };
        if !self.notes.notes.iter().any(|n| n.filename == *target_filename) {
            let handle = *handle;
            self.note_appearance_window = None;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, win, _| win.remove_window());
            });
            return;
        }
        let shared = self.make_note_appearance_shared_state(target_filename);
        let is_light = shared.window_glass_style.is_light();
        gpui_glass_ui::sync_window_blur(*s_hwnd, BackgroundMode::FrostedGlass, is_light);
        let entity = entity.clone();
        cx.defer(move |cx| {
            let _ = entity.update(cx, |view, cx| {
                view.sync_from_state(shared, cx);
            });
        });
    }

    fn open_note_appearance_window_for_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(filename) = self.notes.active_filename() {
            self.open_note_appearance_window(filename, window, cx);
        }
    }

    fn open_note_appearance_window(
        &mut self,
        filename: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, _, opt_hwnd, ref mut existing_file)) = self.note_appearance_window {
            let changed = *existing_file != filename;
            if changed {
                *existing_file = filename;
                self.sync_note_appearance_window(cx);
            }
            if let Some(h) = opt_hwnd {
                gpui_glass_ui::bring_hwnd_to_front(Some(h));
            }
            cx.notify();
            return;
        }

        let ppp = window.scale_factor().max(1.0);
        let work_rect = get_monitor_work_area_for_hwnd(self.hwnd, self.last_observed_pos_px);
        let work_h_logical = ((work_rect[3] - work_rect[1]) as f32 / ppp).max(400.0);
        let logical_h = NOTE_APPEARANCE_WINDOW_HEIGHT
            .min((work_h_logical - 32.0).max(400.0))
            .round();
        let size_px = [
            (NOTE_APPEARANCE_WINDOW_WIDTH * ppp).round() as i32,
            (logical_h * ppp).round() as i32,
        ];
        let saved_px = self
            .config
            .note_appearance_window_pos
            .map(|[x, y]| [x.round() as i32, y.round() as i32]);
        let pos_px = resolve_window_pos_in_work_area(saved_px, size_px, work_rect);

        let shared = self.make_note_appearance_shared_state(&filename);
        let is_light = shared.window_glass_style.is_light();
        let main_entity = cx.entity().clone();
        let main_window_handle = window.window_handle();

        let opts = glass_window_options(
            NOTE_APPEARANCE_WINDOW_TITLE,
            size(px(NOTE_APPEARANCE_WINDOW_WIDTH), px(logical_h)),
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
                NoteAppearanceWindowView::new(
                    shared,
                    s_hwnd,
                    move |action, _win, cx| {
                        let _ = main_win.update(cx, |_, main_window, cx| {
                            main_entity.update(cx, |app, cx| {
                                app.handle_note_appearance_action(action, main_window, cx);
                            });
                        });
                    },
                    cx,
                )
            });
            created_entity = Some(view.downgrade());
            view
        }) {
            if let Some(appear_entity) = created_entity {
                self.note_appearance_window = Some((handle, appear_entity, created_hwnd, filename));
                cx.notify();
            }
        }
    }

    fn handle_note_appearance_action(
        &mut self,
        action: NoteAppearanceAction,
        _main_window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let NoteAppearanceAction::WindowClosed(pos_px) = action {
            if let Some(p) = pos_px {
                self.config.note_appearance_window_pos = Some([p[0] as f32, p[1] as f32]);
            }
            self.note_appearance_window = None;
            self.shown_at = Instant::now();
            self.had_focus_since_show = false;
            if !self.window_hidden && self.view_mode == ViewMode::Editor {
                show_window_to_front(self.hwnd, self.config.always_on_top);
            }
            self.pending_trim_frames = 3;
            let _ = self.config.save();
            cx.notify();
            return;
        }

        let Some(target_filename) = self
            .note_appearance_window
            .as_ref()
            .map(|(_, _, _, name)| name.clone())
        else {
            return;
        };

        let mut trim_frames = false;
        match action {
            NoteAppearanceAction::SetBackgroundPattern(pattern) => {
                self.config.note_theme_mut(&target_filename).background_pattern = Some(pattern);
                trim_frames = true;
            }
            NoteAppearanceAction::SetBackgroundPatternOpacity(op) => {
                let prev = self
                    .glass_style_for_note_file(Some(&target_filename))
                    .pattern_opacity;
                let clamped = op.clamp(
                    config::MIN_GLASS_PATTERN_OPACITY,
                    config::MAX_GLASS_PATTERN_OPACITY,
                );
                if (clamped - prev).abs() < 1e-4
                    && self
                        .config
                        .note_theme(&target_filename)
                        .and_then(|o| o.background_pattern_opacity)
                        .is_some()
                {
                    return;
                }
                self.config
                    .note_theme_mut(&target_filename)
                    .background_pattern_opacity = Some(clamped);
            }
            NoteAppearanceAction::SetBackgroundPatternGridSize(sz) => {
                let prev = self
                    .glass_style_for_note_file(Some(&target_filename))
                    .pattern_grid_size;
                let clamped = sz.clamp(
                    config::MIN_GLASS_PATTERN_GRID_SIZE,
                    config::MAX_GLASS_PATTERN_GRID_SIZE,
                );
                if (clamped - prev).abs() < 1e-4
                    && self
                        .config
                        .note_theme(&target_filename)
                        .and_then(|o| o.background_pattern_grid_size)
                        .is_some()
                {
                    return;
                }
                self.config
                    .note_theme_mut(&target_filename)
                    .background_pattern_grid_size = Some(clamped);
                trim_frames = true;
            }
            NoteAppearanceAction::ResetBackgroundTexture => {
                if let Some(ov) = self.config.note_themes.get_mut(&target_filename) {
                    ov.background_pattern = None;
                    ov.background_pattern_opacity = None;
                    ov.background_pattern_grid_size = None;
                }
                self.config.prune_empty_note_theme(&target_filename);
                trim_frames = true;
            }
            NoteAppearanceAction::SetTintColor(color) => {
                self.config.note_theme_mut(&target_filename).glass_tint_color = color;
                self.config.prune_empty_note_theme(&target_filename);
            }
            NoteAppearanceAction::SetTintOpacity(op) => {
                match op {
                    Some(val) => {
                        let prev = self
                            .glass_style_for_note_file(Some(&target_filename))
                            .opacity;
                        let clamped = val.clamp(0.05, 1.0);
                        if (clamped - prev).abs() < 1e-4
                            && self
                                .config
                                .note_theme(&target_filename)
                                .and_then(|o| o.glass_tint_opacity)
                                .is_some()
                        {
                            return;
                        }
                        self.config.note_theme_mut(&target_filename).glass_tint_opacity =
                            Some(clamped);
                    }
                    None => {
                        if let Some(ov) = self.config.note_themes.get_mut(&target_filename) {
                            ov.glass_tint_opacity = None;
                        }
                        self.config.prune_empty_note_theme(&target_filename);
                    }
                }
            }
            NoteAppearanceAction::SetFont(font_name) => {
                let resolved = register_glass_fonts(cx, &font_name);
                self.config.note_theme_mut(&target_filename).editor_font = Some(resolved);
            }
            NoteAppearanceAction::SetFontSize(sz) => {
                self.config.note_theme_mut(&target_filename).editor_font_size =
                    Some(sz.clamp(10.0, 32.0));
            }
            NoteAppearanceAction::ResetTypography => {
                if let Some(ov) = self.config.note_themes.get_mut(&target_filename) {
                    ov.editor_font = None;
                    ov.editor_font_size = None;
                }
                self.config.prune_empty_note_theme(&target_filename);
            }
            NoteAppearanceAction::ResetAll => {
                self.config.note_themes.remove(&target_filename);
                trim_frames = true;
            }
            NoteAppearanceAction::WindowClosed(_) => unreachable!(),
        }

        self.config.clamp_values();
        self.theme_version = self.theme_version.wrapping_add(1);
        let _ = self.config.save();
        self.ensure_dwm_synced();
        if self.view_mode == ViewMode::Grid {
            self.sync_glance_card_border_colors();
        }
        self.sync_child_styles(cx);
        self.destroy_glance_pool(cx);
        if trim_frames {
            self.pending_trim_frames = 3;
        }
        self.sync_note_appearance_window(cx);
        cx.notify();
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
        let work_w_logical = ((work_rect[2] - work_rect[0]) as f32 / ppp).max(520.0);
        let work_h_logical = ((work_rect[3] - work_rect[1]) as f32 / ppp).max(400.0);
        let logical_w = OPTIONS_WINDOW_WIDTH.min((work_w_logical - 32.0).max(520.0)).round();
        let logical_h = OPTIONS_WINDOW_HEIGHT.min((work_h_logical - 32.0).max(400.0)).round();
        let size_px = [
            (logical_w * ppp).round() as i32,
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
            size(px(logical_w), px(logical_h)),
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
                self.theme_version = self.theme_version.wrapping_add(1);
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::FontSizeChanged(sz) => {
                self.config.editor_font_size = sz;
                self.config.clamp_values();
                self.theme_version = self.theme_version.wrapping_add(1);
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::SetTintPreset(preset) => {
                self.config.glass_tint_preset = preset;
                self.config.glass_tint_color = None;
                self.theme_version = self.theme_version.wrapping_add(1);
                self.ensure_dwm_synced();
                if self.view_mode == ViewMode::Grid {
                    self.sync_glance_card_border_colors();
                }
                if let Some((_, _, s_hwnd)) = self.settings_window {
                    let is_light = self.global_glass_style().is_light();
                    gpui_glass_ui::sync_window_blur(s_hwnd, BackgroundMode::FrostedGlass, is_light);
                }
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::SetTintColor(color) => {
                let prev_global_light = self.global_glass_style().is_light();
                self.config.glass_tint_color = color;
                self.theme_version = self.theme_version.wrapping_add(1);
                let _ = self.config.save();
                let next_global_light = self.global_glass_style().is_light();
                if prev_global_light != next_global_light {
                    if let Some((_, _, s_hwnd)) = self.settings_window {
                        gpui_glass_ui::sync_window_blur(
                            s_hwnd,
                            BackgroundMode::FrostedGlass,
                            next_global_light,
                        );
                    }
                }
                self.ensure_dwm_synced();
                if self.view_mode == ViewMode::Grid {
                    self.sync_glance_card_border_colors();
                }
                self.sync_child_styles(cx);
            }
            SettingsAction::SetTintOpacity(op) => {
                self.config.glass_tint_opacity = op;
                self.config.clamp_values();
                self.theme_version = self.theme_version.wrapping_add(1);
                let _ = self.config.save();
                self.sync_child_styles(cx);
            }
            SettingsAction::SetBackgroundPattern(pattern) => {
                self.config.background_pattern = pattern;
                self.theme_version = self.theme_version.wrapping_add(1);
                let _ = self.config.save();
                if self.view_mode == ViewMode::Grid {
                    self.sync_all_glance_window_states(cx);
                }
                self.destroy_glance_pool(cx);
                self.pending_trim_frames = 3;
            }
            SettingsAction::SetBackgroundPatternOpacity(op) => {
                let prev = self.config.background_pattern_opacity;
                self.config.background_pattern_opacity = op;
                self.config.clamp_values();
                if (self.config.background_pattern_opacity - prev).abs() < 1e-4 {
                    return;
                }
                self.theme_version = self.theme_version.wrapping_add(1);
                let _ = self.config.save();
                if self.view_mode == ViewMode::Grid {
                    self.sync_all_glance_window_states(cx);
                }
                self.destroy_glance_pool(cx);
            }
            SettingsAction::SetBackgroundPatternGridSize(sz) => {
                let prev = self.config.background_pattern_grid_size;
                self.config.background_pattern_grid_size = sz;
                self.config.clamp_values();
                if (self.config.background_pattern_grid_size - prev).abs() < 1e-4 {
                    return;
                }
                self.theme_version = self.theme_version.wrapping_add(1);
                let _ = self.config.save();
                if self.view_mode == ViewMode::Grid {
                    self.sync_all_glance_window_states(cx);
                }
                self.destroy_glance_pool(cx);
                self.pending_trim_frames = 3;
            }
            SettingsAction::SetWindowWidth(w) => {
                self.config.window_size[0] = w;
                self.config.clamp_values();
                if self.view_mode == ViewMode::Editor {
                    self.ensure_window_size_synced(main_window);
                }
                self.destroy_glance_pool(cx);
                let _ = self.config.save();
            }
            SettingsAction::SetWindowHeight(h) => {
                self.config.window_size[1] = h;
                self.config.clamp_values();
                if self.view_mode == ViewMode::Editor {
                    self.ensure_window_size_synced(main_window);
                }
                self.destroy_glance_pool(cx);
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
                self.glance_prewarm_ready = false;
                let _ = self.config.save();
                self.sync_after_active_note_changed(cx);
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
            SettingsAction::ToggleAutoCenter(val) => {
                self.config.auto_center_enabled = val;
                let _ = self.config.save();
            }
            SettingsAction::SetAutoCenterDelaySecs(secs) => {
                self.config.auto_center_delay_secs = secs;
                self.config.clamp_values();
                let _ = self.config.save();
            }
            SettingsAction::ToggleAutoDeleteEmpty(val) => {
                self.config.auto_delete_empty = val;
                let _ = self.config.save();
            }
            SettingsAction::TabChanged(tab) => {
                self.active_settings_tab = tab;
                return;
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
                self.pending_trim_frames = 3;
                let _ = self.config.save();
                cx.notify();
                return;
            }
        }

        self.sync_settings_window(cx);
        self.sync_note_appearance_window(cx);
        cx.notify();
    }

    fn create_and_focus_new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_context_menu();
        if self.search_open {
            self.close_search(false, window, cx);
        }
        if self.view_mode == ViewMode::Grid {
            let new_card_idx = self.notes.notes.len();
            self.begin_exit_grid_mode(true, new_card_idx, GridCloseAction::CreateNewNote, window, cx);
            return;
        }
        self.notes.create_note();
        if let Some(name) = self.notes.active_filename() {
            self.config.note_themes.remove(&name);
        }
        self.notes_version = self.notes_version.wrapping_add(1);
        self.sync_config_note_metadata();
        self.glance_prewarm_ready = false;
        let _ = self.config.save();
        self.grid_selected_idx = self.notes.active_idx;
        let text = self
            .notes
            .active_note()
            .map(|n| n.content.clone())
            .unwrap_or_default();

        self.editor.update(cx, |ed, cx| {
            ed.set_content(text, true, cx);
            ed.focus(window, cx);
        });
        self.sync_after_active_note_changed(cx);
        self.slide_dir = 1.0;
        self.slide_started_at = Some(Instant::now());
        self.flash_bottom_nav(Duration::from_millis(1400), window, cx);
        self.show_toast("New note created");
        cx.notify();
    }

    fn switch_to_note(
        &mut self,
        idx: usize,
        dir_hint: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide_context_menu();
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
            self.sync_after_active_note_changed(cx);
            if is_ed {
                self.slide_dir = dir_hint;
                self.slide_started_at = Some(Instant::now());
                self.flash_bottom_nav(Duration::from_millis(1400), window, cx);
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
        self.hide_context_menu();
        if self.search_open {
            self.close_search(false, window, cx);
        }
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
            self.sync_after_active_note_changed(cx);
            self.slide_dir = if new_idx > prev { 1.0 } else { -1.0 };
            self.slide_started_at = Some(Instant::now());
            self.flash_bottom_nav(Duration::from_millis(1400), window, cx);
            cx.notify();
        } else {
            self.flash_bottom_nav(Duration::from_millis(900), window, cx);
        }
    }

    fn delete_note_at(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_context_menu();
        let deleted_filename = self.notes.notes.get(idx).map(|n| n.filename.clone());
        if self.notes.delete_note(idx) {
            self.last_deleted_theme = deleted_filename.and_then(|name| {
                self.config
                    .note_themes
                    .remove(&name)
                    .map(|ov| (name, ov))
            });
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
            self.sync_after_active_note_changed(cx);
            self.show_toast("Note deleted");
            cx.notify();
        }
    }

    fn delete_note_in_grid(
        &mut self,
        note_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if note_idx >= self.notes.notes.len() {
            return;
        }
        self.delete_note_at(note_idx, window, cx);
        if self.view_mode != ViewMode::Grid {
            return;
        }

        let total_cards = self.notes.notes.len() + 1;
        self.glance_main_card_idx = self
            .notes
            .active_idx
            .min(self.notes.notes.len().saturating_sub(1));
        self.grid_selected_idx = self.grid_selected_idx.min(total_cards - 1);
        if self.grid_hovered_idx.is_some_and(|h| h >= total_cards) {
            self.grid_hovered_idx = None;
        }

        self.ensure_grid_preview_cache();

        let mut pool: VecDeque<GlanceCardWindowEntry> = self.glance_card_windows.drain(..).collect();
        let [work_w_l, work_h_l] = self.glance_work_logical_size();
        let layout = GridLayout::compute(work_w_l, work_h_l, self.editor_logical_size(), total_cards);
        self.grid_scroll_y = self.grid_scroll_y.clamp(0.0, layout.max_scroll_y);

        for card_idx in 0..total_cards {
            if card_idx == self.glance_main_card_idx {
                continue;
            }
            if let Some(mut entry) = pool.pop_front() {
                entry.card_idx = card_idx;
                let state = self.build_glance_card_state(card_idx);
                let card_is_light = state.glass_style.is_light();
                if entry.synced_is_light != card_is_light {
                    sync_window_blur(entry.hwnd, BackgroundMode::FrostedGlass, card_is_light);
                    entry.synced_is_light = card_is_light;
                }
                let ent = entry.entity.clone();
                cx.defer(move |cx| {
                    let _ = ent.update(cx, |view, cx| {
                        view.sync_state(state, cx);
                    });
                });
                self.glance_card_windows.push(entry);
            } else {
                let target_y = layout.card_target_pos(card_idx)[1] - self.grid_scroll_y;
                if total_cards <= 16
                    || (target_y + layout.card_h >= -layout.card_h
                        && target_y <= work_h_l + layout.card_h)
                {
                    self.spawn_glance_card_window(
                        card_idx,
                        self.glance_origin_px,
                        window,
                        cx,
                    );
                }
            }
        }
        for leftover in pool {
            let _ = leftover.handle.update(cx, |_, win, _| win.remove_window());
        }
        self.sync_glance_card_border_colors();
        self.enforce_glance_z_order(self.current_glance_highlight_idx());
        self.apply_glance_frame_positions(window, cx);
        self.pending_trim_frames = 3;
        cx.notify();
    }

    fn shutdown_and_close(&mut self, cx: &mut Context<Self>) {
        self.close_all_editor_overlays(cx);
        self.close_all_glance_windows(cx);
        if self.view_mode == ViewMode::Editor && self.glance_finalize_frames == 0 {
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
        if let Some((handle, _, a_hwnd, _)) = self.note_appearance_window.take() {
            if let Some(p) = get_window_pos_px(a_hwnd) {
                self.config.note_appearance_window_pos = Some([p[0] as f32, p[1] as f32]);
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
                get_foreground_hwnd().is_some_and(|fg| self.owns_hwnd(fg))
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
                    get_foreground_hwnd().is_some_and(|fg| self.owns_hwnd(fg))
                } else {
                    window.is_window_active()
                };
                if is_focused {
                    self.had_focus_since_show = true;
                    self.focus_retry_remaining = 0;
                    self.foreground_at_summon = None;
                }
            }

            let guard_uncloak = self
                .uncloak_frames_remaining
                .max(self.glance_finalize_frames)
                .max(u8::from(self.has_pending_glance_work()));

            if !is_focused
                && Self::should_hide_on_focus_loss(
                    self.config.hide_on_focus_loss,
                    self.config.always_on_top,
                    is_focused,
                    self.had_focus_since_show,
                    self.shown_at.elapsed(),
                    self.startup_frames,
                    guard_uncloak,
                    self.is_resizing(),
                    self.settings_window.is_some() || self.note_appearance_window.is_some(),
                    self.hwnd,
                    self.foreground_at_summon,
                    get_foreground_hwnd(),
                )
            {
                self.hide_to_tray(window, cx);
                return;
            }
            if self.is_context_menu_open() && self.hwnd.is_some() {
                let ov_hwnd = self.context_menu_overlay.as_ref().and_then(|o| o.hwnd);
                let fg = get_foreground_hwnd();
                if fg != self.hwnd && (ov_hwnd.is_none() || fg != ov_hwnd) {
                    self.hide_context_menu();
                }
            }
        }

        if !self.window_hidden
            && self.view_mode == ViewMode::Editor
            && self.uncloak_frames_remaining == 0
            && self.glance_finalize_frames == 0
        {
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
                    self.hide_context_menu();
                }
            }
        }

        if let Some(dirty_at) = self.pos_dirty_since {
            if !self.is_resizing() && dirty_at.elapsed() >= Duration::from_millis(350) {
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
                ViewMode::Grid => self.begin_exit_grid_mode(
                    true,
                    self.glance_main_card_idx,
                    GridCloseAction::KeepActive,
                    window,
                    cx,
                ),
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
                        self.delete_note_in_grid(self.grid_selected_idx, window, cx);
                    }
                } else {
                    self.delete_note_at(self.notes.active_idx, window, cx);
                }
            }
            InAppAction::OpenSettings => self.open_settings_window(window, cx),
            InAppAction::HideWindow => {
                if self.search_open {
                    self.close_search(true, window, cx);
                } else if self.view_mode == ViewMode::Grid {
                    self.begin_exit_grid_mode(
                        true,
                        self.glance_main_card_idx,
                        GridCloseAction::KeepActive,
                        window,
                        cx,
                    );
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
                    let updated = self
                        .editor
                        .update(cx, |ed, cx| ed.toggle_checklist_at_cursor(window, cx));
                    self.sync_active_note_content_from_editor(&updated, cx);
                }
            }
            InAppAction::SearchNotes => {
                if self.view_mode != ViewMode::Editor {
                    return;
                }
                if self.search_open {
                    self.close_search(true, window, cx);
                } else {
                    self.search_open = true;
                    self.search_selected_idx = 0;
                    if !self.config.always_show_chrome {
                        self.top_hovered = false;
                        self.clear_chrome_overlay_backdrop(true);
                    }
                    self.search_input.update(cx, |inp, cx| inp.focus(window, cx));
                }
            }
            InAppAction::FormatBold | InAppAction::FormatItalic | InAppAction::FormatCode => {
                if self.view_mode == ViewMode::Editor {
                    let delim = match action {
                        InAppAction::FormatBold => "**",
                        InAppAction::FormatItalic => "*",
                        _ => "`",
                    };
                    let updated = self
                        .editor
                        .update(cx, |ed, cx| ed.wrap_selection(delim, window, cx));
                    self.sync_active_note_content_from_editor(&updated, cx);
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

    fn handle_grid_keystroke(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.window_hidden || self.recording_target.is_some() || self.view_mode != ViewMode::Grid {
            return false;
        }
        if let Some(action) = match_in_app_action(ks, &self.config.keybinds) {
            self.execute_in_app_action(action, window, cx);
            return true;
        }
        if matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. }) {
            return false;
        }
        let total_cards = self.notes.notes.len() + 1;
        let [work_w_l, work_h_l] = self.glance_work_logical_size();
        let layout = GridLayout::compute(work_w_l, work_h_l, self.editor_logical_size(), total_cards);
        let cur = self.grid_selected_idx.min(total_cards - 1);
        if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.shift {
            match ks.key.as_str() {
                "left" | "right" | "up" | "down" | "home" | "end" => {
                    let next = match ks.key.as_str() {
                        "left" => cur.saturating_sub(1),
                        "right" => (cur + 1).min(total_cards - 1),
                        "up" => cur.saturating_sub(layout.cols),
                        "down" => (cur + layout.cols).min(total_cards - 1),
                        "home" => 0,
                        _ => total_cards - 1,
                    };
                    self.grid_selected_idx = next;
                    self.grid_keyboard_nav = true;
                    self.grid_scroll_y =
                        layout.scroll_y_to_reveal(next, self.grid_scroll_y, work_h_l);
                    self.sync_all_glance_window_states(cx);
                    self.sync_glance_card_border_colors();
                    if matches!(self.grid_anim_phase, GridAnimPhase::Idle) {
                        self.enforce_glance_z_order(self.current_glance_highlight_idx());
                    }
                    self.apply_glance_frame_positions(window, cx);
                    cx.notify();
                    return true;
                }
                "pageup" => {
                    self.grid_scroll_y =
                        (self.grid_scroll_y - work_h_l * 0.8).clamp(0.0, layout.max_scroll_y);
                    self.apply_glance_frame_positions(window, cx);
                    cx.notify();
                    return true;
                }
                "pagedown" => {
                    self.grid_scroll_y =
                        (self.grid_scroll_y + work_h_l * 0.8).clamp(0.0, layout.max_scroll_y);
                    self.apply_glance_frame_positions(window, cx);
                    cx.notify();
                    return true;
                }
                "enter" => {
                    if cur >= self.notes.notes.len() {
                        self.begin_exit_grid_mode(
                            true,
                            cur,
                            GridCloseAction::CreateNewNote,
                            window,
                            cx,
                        );
                    } else {
                        self.begin_exit_grid_mode(
                            true,
                            cur,
                            GridCloseAction::SelectNote(cur),
                            window,
                            cx,
                        );
                    }
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn apply_grid_scroll_delta(
        &mut self,
        dy: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Grid
            || matches!(self.grid_anim_phase, GridAnimPhase::Closing { .. })
        {
            return;
        }
        let [work_w_l, work_h_l] = self.glance_work_logical_size();
        let layout = GridLayout::compute(
            work_w_l,
            work_h_l,
            self.editor_logical_size(),
            self.notes.notes.len() + 1,
        );
        if layout.max_scroll_y > 0.0 && dy.abs() > 0.001 {
            let next = (self.grid_scroll_y + dy).clamp(0.0, layout.max_scroll_y);
            if (next - self.grid_scroll_y).abs() > 0.01 {
                self.grid_scroll_y = next;
                self.apply_glance_frame_positions(window, cx);
                cx.notify();
            }
        }
    }

    fn handle_glance_action(
        &mut self,
        action: GlanceAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Grid {
            return;
        }
        match action {
            GlanceAction::SelectCard(card_idx) => {
                if card_idx < self.notes.notes.len() {
                    self.begin_exit_grid_mode(
                        true,
                        card_idx,
                        GridCloseAction::SelectNote(card_idx),
                        window,
                        cx,
                    );
                }
            }
            GlanceAction::CreateNewNote => {
                let anchor = self.notes.notes.len();
                self.begin_exit_grid_mode(
                    true,
                    anchor,
                    GridCloseAction::CreateNewNote,
                    window,
                    cx,
                );
            }
            GlanceAction::OpenNoteAppearance(note_idx) => {
                if let Some(n) = self.notes.notes.get(note_idx) {
                    let filename = n.filename.clone();
                    self.open_note_appearance_window(filename, window, cx);
                }
            }
            GlanceAction::CopyNote(note_idx) => {
                if let Some(n) = self.notes.notes.get(note_idx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(n.content.clone()));
                    self.show_toast("Copied note to clipboard");
                    cx.notify();
                }
            }
            GlanceAction::DeleteNote(note_idx) => {
                self.delete_note_in_grid(note_idx, window, cx);
            }
            GlanceAction::Dismiss => {
                self.begin_exit_grid_mode(
                    true,
                    self.glance_main_card_idx,
                    GridCloseAction::KeepActive,
                    window,
                    cx,
                );
            }
            GlanceAction::KeyDown(ks) => {
                let _ = self.handle_grid_keystroke(&ks, window, cx);
            }
            GlanceAction::Scroll { delta_y } => {
                self.apply_grid_scroll_delta(delta_y, window, cx);
            }
            GlanceAction::HoverChanged { card_idx, hovered } => {
                let prev = self.grid_hovered_idx;
                let next = if hovered {
                    self.grid_keyboard_nav = false;
                    Some(card_idx)
                } else if self.grid_hovered_idx == Some(card_idx) {
                    None
                } else {
                    return;
                };
                if prev != next {
                    self.grid_hovered_idx = next;
                    let mut changed = Vec::with_capacity(2);
                    if let Some(p) = prev {
                        changed.push(p);
                    }
                    if let Some(n) = next
                        && !changed.contains(&n)
                    {
                        changed.push(n);
                    }
                    self.sync_glance_cards_by_indices(&changed, cx);
                    self.sync_glance_card_border_colors();
                    if matches!(self.grid_anim_phase, GridAnimPhase::Idle) {
                        self.enforce_glance_z_order(self.current_glance_highlight_idx());
                    }
                    cx.notify();
                }
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_hidden || self.recording_target.is_some() {
            return;
        }
        if self.is_context_menu_open() {
            self.hide_context_menu();
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                return;
            }
        }
        if self.view_mode == ViewMode::Grid {
            if self.handle_grid_keystroke(&event.keystroke, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.search_open
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
        {
            match event.keystroke.key.as_str() {
                "escape" => {
                    self.close_search(true, window, cx);
                    cx.stop_propagation();
                    return;
                }
                "up" => {
                    let query = self.search_input.read(cx).text().to_string();
                    let matches = search_matching_note_indices(&self.notes.notes, &query);
                    if !matches.is_empty() {
                        let cur = self.search_selected_idx.min(matches.len() - 1);
                        self.search_selected_idx = cur.saturating_sub(1);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    let query = self.search_input.read(cx).text().to_string();
                    let matches = search_matching_note_indices(&self.notes.notes, &query);
                    if !matches.is_empty() {
                        let cur = self.search_selected_idx.min(matches.len() - 1);
                        self.search_selected_idx = (cur + 1).min(matches.len() - 1);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    let query = self.search_input.read(cx).text().to_string();
                    let matches = search_matching_note_indices(&self.notes.notes, &query);
                    if let Some(&idx) = matches
                        .get(self.search_selected_idx.min(matches.len().saturating_sub(1)))
                    {
                        self.select_search_result(idx, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if let Some(action) = match_in_app_action(&event.keystroke, &self.config.keybinds) {
            self.execute_in_app_action(action, window, cx);
            cx.stop_propagation();
        }
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide_context_menu();
        if self.window_hidden || self.recording_target.is_some() {
            self.scroll_note_switcher.reset();
            return;
        }
        if self.view_mode == ViewMode::Grid {
            let dy = match event.delta {
                ScrollDelta::Lines(p) => -p.y * 64.0,
                ScrollDelta::Pixels(p) => -f32::from(p.y),
            };
            self.apply_grid_scroll_delta(dy, window, cx);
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

struct ChromeOverlayBackdrop {
    image: Arc<RenderImage>,
    is_light: bool,
    custom_tint_rgb: Option<[u8; 3]>,
}

impl ChromeOverlayBackdrop {
    fn matches_style(&self, style: &GlassStyle) -> bool {
        self.is_light == style.is_light() && self.custom_tint_rgb == style.custom_tint_rgb
    }
}

fn chrome_overlay_tint_rgb(style: &GlassStyle) -> [u8; 3] {
    if let Some(rgb) = style.custom_tint_rgb {
        rgb
    } else if style.is_light() {
        [246, 246, 246]
    } else {
        [28, 28, 28]
    }
}

fn search_matching_note_indices(notes: &[notes::Note], query: &str) -> Vec<usize> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        (0..notes.len()).collect()
    } else {
        notes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.content.to_ascii_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }
}

fn build_search_highlight_runs(
    line: &str,
    query_lower: &str,
    font_family: &str,
    base_color: gpui::Hsla,
    highlight_bg: gpui::Hsla,
) -> Vec<TextRun> {
    let normal_font = editor_font(font_family, false, false);
    if line.is_empty() {
        return Vec::new();
    }
    if query_lower.is_empty() {
        return vec![TextRun {
            len: line.len(),
            font: normal_font,
            color: base_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }

    let bold_font = editor_font(font_family, true, false);
    let lower = line.to_ascii_lowercase();
    let mut runs = Vec::new();
    let mut cursor = 0usize;
    let q_len = query_lower.len();

    while cursor < line.len() {
        if let Some(rel) = lower[cursor..].find(query_lower) {
            let m_start = cursor + rel;
            let m_end = m_start + q_len;
            if line.is_char_boundary(m_start) && line.is_char_boundary(m_end) {
                if m_start > cursor {
                    runs.push(TextRun {
                        len: m_start - cursor,
                        font: normal_font.clone(),
                        color: base_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                }
                runs.push(TextRun {
                    len: m_end - m_start,
                    font: bold_font.clone(),
                    color: base_color,
                    background_color: Some(highlight_bg),
                    underline: None,
                    strikethrough: None,
                });
                cursor = m_end;
                continue;
            }
            if let Some(ch) = line[cursor..].chars().next() {
                let next = cursor + ch.len_utf8();
                runs.push(TextRun {
                    len: next - cursor,
                    font: normal_font.clone(),
                    color: base_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
                cursor = next;
            } else {
                break;
            }
        } else {
            runs.push(TextRun {
                len: line.len() - cursor,
                font: normal_font,
                color: base_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
            break;
        }
    }

    runs
}

/// Returns `(acrylic_wash_bg, fallback_bg, divider_border)` for in-window chrome overlays.
fn chrome_overlay_colors(style: &GlassStyle) -> (gpui::Hsla, gpui::Hsla, gpui::Hsla) {
    let [r, g, b] = chrome_overlay_tint_rgb(style);
    if style.is_light() {
        (
            rgba_u8(r, g, b, 108),
            rgba_u8(r, g, b, 206),
            rgba_u8(0, 0, 0, 38),
        )
    } else {
        (
            rgba_u8(r, g, b, 96),
            rgba_u8(r, g, b, 198),
            rgba_u8(255, 255, 255, 52),
        )
    }
}

fn compute_chrome_strip_capture_rects(
    win_rect_px: [i32; 4],
    is_top: bool,
    bar_h_logical: f32,
    scale: f32,
) -> ([i32; 4], [i32; 4]) {
    let scale = scale.max(1.0);
    let corner_inset = (3.0 * scale).ceil() as i32;
    let bar_h_px = (bar_h_logical * scale).round() as i32;
    let inner_bleed = (12.0 * scale).round() as i32;
    let left = win_rect_px[0] + corner_inset;
    let right = (win_rect_px[2] - corner_inset).max(left + 4);
    if is_top {
        let top = win_rect_px[1] + corner_inset;
        let max_bottom = (win_rect_px[3] - corner_inset).max(top + 4);
        let crop_bottom = (win_rect_px[1] + bar_h_px).clamp(top + 4, max_bottom);
        let cap_bottom = (crop_bottom + inner_bleed).clamp(crop_bottom, max_bottom);
        ([left, top, right, cap_bottom], [left, top, right, crop_bottom])
    } else {
        let bottom = win_rect_px[3] - corner_inset;
        let min_top = (win_rect_px[1] + corner_inset).min(bottom - 4);
        let crop_top = (win_rect_px[3] - bar_h_px).clamp(min_top, bottom - 4);
        let cap_top = (crop_top - inner_bleed).clamp(min_top, crop_top);
        ([left, cap_top, right, bottom], [left, crop_top, right, bottom])
    }
}

fn render_blurred_backdrop_layer(img: Arc<RenderImage>) -> gpui::Div {
    gpui::div().absolute().inset_0().child(
        canvas(
            |_, _, _| {},
            move |rect, _, window, _| {
                let _ = window.paint_image(rect, rect, px(0.0).into(), img.clone(), 0, false);
            },
        )
        .size_full(),
    )
}

fn compute_chrome_hover(
    y: f32,
    viewport_h: f32,
    prev_top: bool,
    prev_bottom: bool,
) -> (bool, bool) {
    if viewport_h <= 0.0 || y < 0.0 || y > viewport_h {
        return (false, false);
    }
    let mut top = if prev_top {
        y <= TOP_BAR_HEIGHT + 4.0
    } else {
        y <= CHROME_HOVER_TRIGGER
    };
    let mut bottom = if prev_bottom {
        y >= viewport_h - BOTTOM_BAR_HEIGHT - 4.0
    } else {
        y >= viewport_h - CHROME_HOVER_TRIGGER
    };
    if top && bottom && viewport_h < TOP_BAR_HEIGHT + BOTTOM_BAR_HEIGHT + 16.0 {
        if y < viewport_h * 0.5 {
            bottom = false;
        } else {
            top = false;
        }
    }
    (top, bottom)
}

impl Render for RapidNotesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush_stale_overlay_backdrops(window);
        let style = self.current_glass_style();
        let palette = style.palette();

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
                    let nav_flashing = self
                        .nav_flash_until
                        .is_some_and(|until| Instant::now() < until);
                    if self.config.always_show_chrome || self.bottom_hovered || nav_flashing {
                        BOTTOM_BAR_HEIGHT + 8.0
                    } else {
                        16.0
                    }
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

        if self.slide_started_at.is_some() || self.toast.is_some() {
            window.request_animation_frame();
        }

        let resize_entity_move = cx.entity().clone();
        let resize_entity_up = cx.entity().clone();
        let resize_capture_layer = div().absolute().size_0().child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let entity_move = resize_entity_move.clone();
                    window.on_mouse_event(move |_ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && entity_move.read(cx).is_resizing()
                            && entity_move.update(cx, |this, cx| this.update_resize_drag(cx))
                        {
                            window.bounds_changed(cx);
                        }
                    });
                    let entity_up = resize_entity_up.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && ev.button == MouseButton::Left
                            && entity_up.read(cx).is_resizing()
                        {
                            entity_up.update(cx, |this, cx| this.finish_resize_drag(cx));
                            window.bounds_changed(cx);
                        }
                    });
                },
            )
            .size_0(),
        );

        let body: AnyElement = match self.view_mode {
            ViewMode::Editor => self.render_editor_view(&style, window, cx),
            ViewMode::Grid => self.render_grid_view(&style, window, cx),
        };

        let root = match self.view_mode {
            ViewMode::Editor => glass_surface_container(&style),
            ViewMode::Grid => div().relative().size_full().flex().flex_col().overflow_hidden(),
        };

        root.relative()
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::on_key_down))
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, _| {
                if ev.button != MouseButton::Right {
                    this.hide_context_menu();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, _, _| {
                    this.hide_context_menu();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if !this.is_resizing()
                    && this.view_mode == ViewMode::Editor
                    && !this.config.always_show_chrome
                {
                    let h = f32::from(window.viewport_size().height);
                    let y = f32::from(ev.position.y);
                    let (mut top_h, mut bot_h) =
                        compute_chrome_hover(y, h, this.top_hovered, this.bottom_hovered);
                    if this.editor.read(cx).is_selecting() {
                        top_h &= this.top_hovered;
                        bot_h &= this.bottom_hovered;
                    }
                    if top_h != this.top_hovered || bot_h != this.bottom_hovered {
                        let was_nav_flashing = this
                            .nav_flash_until
                            .is_some_and(|until| Instant::now() < until);
                        if top_h && !this.top_hovered {
                            this.capture_chrome_overlay_backdrop(true, window, cx);
                        } else if !top_h && this.top_hovered {
                            this.clear_chrome_overlay_backdrop(true);
                        }
                        if bot_h && !this.bottom_hovered && !was_nav_flashing {
                            this.capture_chrome_overlay_backdrop(false, window, cx);
                        } else if !bot_h && this.bottom_hovered && !was_nav_flashing {
                            this.clear_chrome_overlay_backdrop(false);
                        }
                        this.top_hovered = top_h;
                        this.bottom_hovered = bot_h;
                        cx.notify();
                    }
                }
            }))
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .child(resize_capture_layer)
            .child(body)
            .when_some(toast_el, |el, toast| el.child(toast))
    }
}

impl RapidNotesApp {
    fn restore_last_deleted_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notes.undo_delete() {
            if let Some((_, ov)) = self.last_deleted_theme.take()
                && let Some(restored_name) = self.notes.active_filename()
            {
                self.config.note_themes.insert(restored_name, ov);
            }
            self.notes_version = self.notes_version.wrapping_add(1);
            self.sync_config_note_metadata();
            let _ = self.config.save();
            let text = self
                .notes
                .active_note()
                .map(|n| n.content.clone())
                .unwrap_or_default();
            self.editor.update(cx, |ed, cx| {
                ed.set_content(text, true, cx);
                ed.focus(window, cx);
            });
            self.sync_after_active_note_changed(cx);
            self.show_toast("Restored deleted note");
            cx.notify();
        }
    }

    fn hide_overlay_entry<V: 'static>(entry: &mut Option<NativeOverlayEntry<V>>) {
        if let Some(ov) = entry.as_mut()
            && ov.visible
        {
            ov.visible = false;
            ov.cloaked = true;
            ov.warmup_frames = 0;
            ov.last_rect_px = None;
            set_window_cloaked(ov.hwnd, true);
            hide_window(ov.hwnd);
        }
    }

    fn close_overlay_entry<V: 'static>(
        entry: &mut Option<NativeOverlayEntry<V>>,
        cx: &mut App,
    ) {
        if let Some(ov) = entry.take() {
            let _ = ov.handle.update(cx, |_, win, _| win.remove_window());
        }
    }

    fn is_context_menu_open(&self) -> bool {
        self.context_menu_overlay
            .as_ref()
            .is_some_and(|ov| ov.visible)
    }

    fn hide_context_menu(&mut self) {
        Self::hide_overlay_entry(&mut self.context_menu_overlay);
    }

    fn hide_all_editor_overlays(&mut self) {
        self.hide_context_menu();
    }

    fn close_all_editor_overlays(&mut self, cx: &mut App) {
        Self::close_overlay_entry(&mut self.context_menu_overlay, cx);
    }

    fn step_overlay_entry_warmup<V: 'static>(entry: &mut Option<NativeOverlayEntry<V>>) {
        if let Some(ov) = entry.as_mut()
            && ov.visible
            && ov.warmup_frames > 0
        {
            ov.warmup_frames -= 1;
            if ov.warmup_frames == 0 && ov.cloaked {
                sync_window_blur(ov.hwnd, BackgroundMode::FrostedGlass, ov.synced_is_light);
                flush_dwm();
                set_window_cloaked(ov.hwnd, false);
                ov.cloaked = false;
            }
        }
    }

    fn step_overlay_warmups(&mut self) {
        Self::step_overlay_entry_warmup(&mut self.context_menu_overlay);
    }

    fn clear_chrome_overlay_backdrop(&mut self, is_top: bool) {
        let slot = if is_top {
            &mut self.top_overlay_backdrop
        } else {
            &mut self.bottom_overlay_backdrop
        };
        if let Some(old) = slot.take() {
            self.stale_overlay_backdrops.push(old.image);
        }
    }

    fn clear_all_chrome_overlay_backdrops(&mut self) {
        self.clear_chrome_overlay_backdrop(true);
        self.clear_chrome_overlay_backdrop(false);
    }

    fn flush_stale_overlay_backdrops(&mut self, window: &mut Window) {
        for img in self.stale_overlay_backdrops.drain(..) {
            let _ = window.drop_image(img);
        }
    }

    fn capture_chrome_overlay_backdrop(&mut self, is_top: bool, window: &Window, cx: &App) {
        if self.view_mode != ViewMode::Editor
            || self.window_hidden
            || self.config.always_show_chrome
            || self.uncloak_frames_remaining > 0
            || self.is_resizing()
        {
            return;
        }
        let Some(win_rect) = get_window_rect_px(self.hwnd) else {
            return;
        };
        let bar_h = if is_top {
            TOP_BAR_HEIGHT
        } else {
            BOTTOM_BAR_HEIGHT
        };
        let (capture_rect, crop_rect) = compute_chrome_strip_capture_rects(
            win_rect,
            is_top,
            bar_h,
            window.scale_factor(),
        );
        let Some(image) = capture_blurred_region_image(
            capture_rect,
            crop_rect,
            window.scale_factor(),
            5,
            cx.svg_renderer(),
        ) else {
            return;
        };
        let style = self.current_glass_style();
        self.clear_chrome_overlay_backdrop(is_top);
        let entry = ChromeOverlayBackdrop {
            image,
            is_light: style.is_light(),
            custom_tint_rgb: style.custom_tint_rgb,
        };
        if is_top {
            self.top_overlay_backdrop = Some(entry);
        } else {
            self.bottom_overlay_backdrop = Some(entry);
        }
    }

    fn flash_bottom_nav(&mut self, duration: Duration, window: &Window, cx: &App) {
        let was_showing =
            self.bottom_hovered || self.nav_flash_until.is_some_and(|u| Instant::now() < u);
        if !was_showing && !self.config.always_show_chrome && self.view_mode == ViewMode::Editor {
            self.capture_chrome_overlay_backdrop(false, window, cx);
        }
        self.nav_flash_until = Some(Instant::now() + duration);
    }

    fn poll_chrome_hover_from_cursor(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.view_mode != ViewMode::Editor
            || self.window_hidden
            || self.config.always_show_chrome
            || self.is_resizing()
            || !(self.top_hovered || self.bottom_hovered)
        {
            return;
        }
        let Some(cursor) = get_cursor_pos_px() else {
            return;
        };
        let Some(rect) = get_window_rect_px(self.hwnd) else {
            return;
        };
        let scale = window.scale_factor().max(1.0);
        let viewport_h = f32::from(window.viewport_size().height);

        let (mut next_top, mut next_bot) = if cursor[0] < rect[0]
            || cursor[0] > rect[2]
            || cursor[1] < rect[1]
            || cursor[1] > rect[3]
        {
            (false, false)
        } else {
            let local_y = (cursor[1] - rect[1]) as f32 / scale;
            compute_chrome_hover(local_y, viewport_h, self.top_hovered, self.bottom_hovered)
        };

        if self.editor.read(cx).is_selecting() {
            next_top &= self.top_hovered;
            next_bot &= self.bottom_hovered;
        }

        if next_top != self.top_hovered || next_bot != self.bottom_hovered {
            if !next_top && self.top_hovered {
                self.clear_chrome_overlay_backdrop(true);
            }
            if !next_bot
                && self.bottom_hovered
                && !self.nav_flash_until.is_some_and(|u| Instant::now() < u)
            {
                self.clear_chrome_overlay_backdrop(false);
            }
            self.top_hovered = next_top;
            self.bottom_hovered = next_bot;
            cx.notify();
        }
    }

    fn apply_overlay_geometry<V: 'static>(
        entry: &mut NativeOverlayEntry<V>,
        pos_px: [i32; 2],
        size_px: [i32; 2],
        always_on_top: bool,
        is_light: bool,
        cx: &mut Context<Self>,
    ) {
        if entry.synced_always_on_top != always_on_top {
            set_window_always_on_top(entry.hwnd, always_on_top);
            entry.synced_always_on_top = always_on_top;
        }
        if entry.synced_is_light != is_light {
            sync_window_blur(entry.hwnd, BackgroundMode::FrostedGlass, is_light);
            entry.synced_is_light = is_light;
        }
        if !entry.visible {
            entry.visible = true;
            entry.cloaked = true;
            entry.warmup_frames = 2;
            set_window_cloaked(entry.hwnd, true);
            show_overlay_window_px_no_activate(entry.hwnd, pos_px, size_px, always_on_top);
            entry.last_rect_px = Some((pos_px, size_px));
            let _ = entry.handle.update(cx, |_, win, cx| {
                win.bounds_changed(cx);
            });
            cx.notify();
        } else if entry.last_rect_px != Some((pos_px, size_px)) {
            show_overlay_window_px_no_activate(entry.hwnd, pos_px, size_px, always_on_top);
            entry.last_rect_px = Some((pos_px, size_px));
            let _ = entry.handle.update(cx, |_, win, cx| {
                win.bounds_changed(cx);
            });
        }
    }

    fn open_editor_context_menu(
        &mut self,
        click_pos: Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != ViewMode::Editor
            || self.window_hidden
            || self.uncloak_frames_remaining > 0
            || self.is_resizing()
            || self.slide_started_at.is_some()
        {
            return;
        }

        let (has_selection, format_state) = {
            let ed = self.editor.read(cx);
            (ed.has_selection(), ed.current_selection_format_state())
        };
        let can_paste = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .is_some();

        let scale = window.scale_factor().max(1.0);
        let glass_style = self.current_glass_style();
        let is_light = glass_style.is_light();
        let always_on_top = self.config.always_on_top;

        let menu_state = ContextMenuOverlayState {
            glass_style,
            format_state,
            has_selection,
            can_paste,
            keybinds: ContextMenuKeybinds::from_keybinds(&self.config.keybinds),
        };
        let client_size_px = [
            (CONTEXT_MENU_WIDTH * scale).round() as i32,
            (CONTEXT_MENU_HEIGHT * scale).round() as i32,
        ];
        let anchor_px = get_cursor_pos_px()
            .or_else(|| {
                get_window_rect_px(self.hwnd).map(|rect_px| {
                    [
                        rect_px[0] + (f32::from(click_pos.x) * scale).round() as i32,
                        rect_px[1] + (f32::from(click_pos.y) * scale).round() as i32,
                    ]
                })
            })
            .unwrap_or([240, 180]);

        if self.context_menu_overlay.is_none() {
            let main_entity = cx.entity().downgrade();
            let editor_entity = self.editor.downgrade();
            let main_win = window.window_handle();
            let opts = glass_overlay_window_options(
                "Rapid Notes Context Menu",
                size(px(CONTEXT_MENU_WIDTH), px(CONTEXT_MENU_HEIGHT)),
            );
            let mut created_hwnd = None;
            let mut created_entity = None;
            if let Ok(handle) = cx.open_window(opts, |win, cx| {
                let ov_hwnd = extract_hwnd(win);
                created_hwnd = ov_hwnd;
                configure_no_activate_overlay_window(ov_hwnd, self.hwnd);
                set_window_always_on_top(ov_hwnd, always_on_top);
                sync_window_blur(ov_hwnd, BackgroundMode::FrostedGlass, is_light);
                set_window_cloaked(ov_hwnd, true);
                hide_window(ov_hwnd);

                let view = cx.new(|_| {
                    ContextMenuOverlayView::new(menu_state, move |action, cx| {
                        let main_entity = main_entity.clone();
                        let editor_entity = editor_entity.clone();
                        cx.defer(move |cx| {
                            let _ = main_entity.update(cx, |app, cx| {
                                app.hide_context_menu();
                                cx.notify();
                            });
                            let _ = main_win.update(cx, |_, win, cx| {
                                let _ = editor_entity.update(cx, |ed, cx| {
                                    ed.apply_context_menu_action(action, win, cx);
                                });
                            });
                        });
                    })
                });
                created_entity = Some(view.downgrade());
                view
            }) && let Some(entity) = created_entity
            {
                self.context_menu_overlay = Some(NativeOverlayEntry {
                    handle,
                    entity,
                    hwnd: created_hwnd,
                    visible: false,
                    cloaked: true,
                    warmup_frames: 0,
                    last_rect_px: None,
                    synced_is_light: is_light,
                    synced_always_on_top: always_on_top,
                });
            }
        } else if let Some(ref ov) = self.context_menu_overlay {
            let _ = ov.entity.update(cx, |view, cx| {
                view.update_state(menu_state, cx);
            });
        }

        if let Some(mut entry) = self.context_menu_overlay.take() {
            let frame_overhead = get_window_frame_overhead_px(entry.hwnd);
            let outer_size_px = [
                client_size_px[0] + frame_overhead[0],
                client_size_px[1] + frame_overhead[1],
            ];
            let pos_px =
                clamp_popup_pos_to_monitor_px(anchor_px, outer_size_px[0], outer_size_px[1]);
            Self::apply_overlay_geometry(
                &mut entry,
                pos_px,
                outer_size_px,
                always_on_top,
                is_light,
                cx,
            );
            self.context_menu_overlay = Some(entry);
            self.wake_state.wake();
        }
    }

    fn start_resize_drag(
        &mut self,
        edge: ResizeEdge,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let scale = window.scale_factor().max(1.0);
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let size_l = if vp_w >= 100.0 && vp_h >= 100.0 {
            [vp_w.round(), vp_h.round()]
        } else {
            self.editor_logical_size()
        };
        let rect_px = get_window_rect_px(self.hwnd).unwrap_or_else(|| {
            let pos = self.last_observed_pos_px.unwrap_or([0, 0]);
            [
                pos[0],
                pos[1],
                pos[0] + (size_l[0] * scale).round() as i32,
                pos[1] + (size_l[1] * scale).round() as i32,
            ]
        });
        let cursor_px = get_cursor_pos_px().unwrap_or([rect_px[2], rect_px[3]]);
        self.resize_drag_edge = Some(edge);
        self.resize_start_cursor_px = cursor_px;
        self.resize_start_rect_px = rect_px;
        self.resize_start_size = size_l;
        self.resize_start_scale = scale;
        self.top_hovered = false;
        self.bottom_hovered = false;
        self.clear_all_chrome_overlay_backdrops();
        self.hide_all_editor_overlays();
        cx.notify();
    }

    fn update_resize_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(edge) = self.resize_drag_edge else {
            return false;
        };
        let Some(cur_cursor_px) = get_cursor_pos_px() else {
            return false;
        };
        let (new_size_l, new_pos_px, new_size_px) = compute_resize_rect(
            edge,
            self.resize_start_rect_px,
            self.resize_start_size,
            self.resize_start_cursor_px,
            cur_cursor_px,
            self.resize_start_scale,
        );
        if self.config.window_size == new_size_l
            && (!(edge.has_west() || edge.has_north())
                || self.last_observed_pos_px == Some(new_pos_px))
        {
            return false;
        }
        self.config.window_size = new_size_l;
        let logical_size_px = [
            (new_size_l[0] * self.resize_start_scale).round() as i32,
            (new_size_l[1] * self.resize_start_scale).round() as i32,
        ];
        self.last_applied_size = Some((new_size_l, logical_size_px));
        position_window_px_no_activate(self.hwnd, new_pos_px, new_size_px);
        if edge.has_west() || edge.has_north() {
            self.last_observed_pos_px = Some(new_pos_px);
            self.config.window_pos = Some([new_pos_px[0] as f32, new_pos_px[1] as f32]);
        }
        cx.notify();
        true
    }

    fn finish_resize_drag(&mut self, cx: &mut Context<Self>) {
        if self.resize_drag_edge.take().is_none() {
            return;
        }
        if let Some(pos_px) = get_window_pos_px(self.hwnd) {
            self.last_observed_pos_px = Some(pos_px);
            self.config.window_pos = Some([pos_px[0] as f32, pos_px[1] as f32]);
        }
        self.backdrop.invalidate();
        self.ensure_dwm_synced();
        let _ = self.config.save();
        self.destroy_glance_pool(cx);
        self.sync_settings_window(cx);
        cx.notify();
    }

    fn close_search(&mut self, focus_editor: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search_selected_idx = 0;
        self.search_input.update(cx, |i, cx| i.set_text("", cx));
        if focus_editor && self.view_mode == ViewMode::Editor {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        cx.notify();
    }

    fn select_search_result(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(false, window, cx);
        if idx < self.notes.notes.len() && idx != self.notes.active_idx {
            let dir = if idx > self.notes.active_idx { 1.0 } else { -1.0 };
            self.switch_to_note(idx, dir, window, cx);
        } else if self.view_mode == ViewMode::Editor {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
            cx.notify();
        }
    }

    fn render_editor_view(
        &mut self,
        style: &GlassStyle,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = style.palette();
        let (wash_bg, fallback_bg, divider_border) = chrome_overlay_colors(style);
        let [tint_r, tint_g, tint_b] = chrome_overlay_tint_rgb(style);
        let entity = cx.entity().clone();
        let nav_flashing = self
            .nav_flash_until
            .is_some_and(|until| Instant::now() < until);
        if !nav_flashing && self.nav_flash_until.is_some() {
            self.nav_flash_until = None;
            if !self.bottom_hovered {
                self.clear_chrome_overlay_backdrop(false);
            }
        }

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
        let note_appearance_open = self.note_appearance_window.is_some();
        let docked = self.config.always_show_chrome;
        let show_top = docked || self.top_hovered;
        let show_bottom = docked || self.bottom_hovered || nav_flashing;
        let top_backdrop_img = (!docked)
            .then(|| {
                self.top_overlay_backdrop
                    .as_ref()
                    .filter(|b| b.matches_style(style))
                    .map(|b| b.image.clone())
            })
            .flatten();
        let bottom_backdrop_img = (!docked)
            .then(|| {
                self.bottom_overlay_backdrop
                    .as_ref()
                    .filter(|b| b.matches_style(style))
                    .map(|b| b.image.clone())
            })
            .flatten();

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

        let inline_search_view = self.search_open.then(|| {
            let query_raw = self.search_input.read(cx).text().trim().to_string();
            let query_lower = query_raw.to_ascii_lowercase();
            let matched_indices = search_matching_note_indices(&self.notes.notes, &query_raw);
            let match_count = matched_indices.len();
            let selected_pos = if match_count == 0 {
                0
            } else {
                self.search_selected_idx.min(match_count - 1)
            };

            let card_bg = if style.is_light() {
                rgba_u8(tint_r, tint_g, tint_b, 64)
            } else {
                rgba_u8(tint_r, tint_g, tint_b, 54)
            };
            let card_hover_bg = if style.is_light() {
                rgba_u8(tint_r, tint_g, tint_b, 128)
            } else {
                rgba_u8(tint_r, tint_g, tint_b, 114)
            };
            let card_selected_border = if style.is_light() {
                rgba_u8(0, 0, 0, 72)
            } else {
                rgba_u8(255, 255, 255, 90)
            };
            let highlight_bg = if style.is_light() {
                rgba_u8(0, 0, 0, 32)
            } else {
                rgba_u8(255, 255, 255, 42)
            };
            let count_label = if query_lower.is_empty() {
                format!("{total} notes")
            } else {
                format!("{match_count} / {total}")
            };

            let results_body: AnyElement = if matched_indices.is_empty() {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .font(ui_font(false))
                    .text_size(px(12.5))
                    .text_color(p.muted_text)
                    .child("No matching notes")
                    .into_any_element()
            } else {
                div()
                    .id("rn_search_results")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pt(px(10.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(matched_indices.into_iter().enumerate().map(|(pos, idx)| {
                        let note = &self.notes.notes[idx];
                        let is_selected = pos == selected_pos;
                        let is_current = idx == active_idx;
                        let rel_time = format_relative_time(note.modified_epoch);
                        let note_font = self
                            .config
                            .effective_editor_font_for_note(Some(&note.filename))
                            .to_string();
                        let preview_lines = note.preview_lines(4);
                        let has_content = !note.content.trim().is_empty();

                        let preview_el: AnyElement = if !has_content {
                            div()
                                .font(editor_font(&note_font, false, false))
                                .text_size(px(12.5))
                                .line_height(px(17.5))
                                .text_color(p.muted_text)
                                .child("Empty note")
                                .into_any_element()
                        } else {
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .children(preview_lines.into_iter().map(|line| {
                                    if line.is_empty() {
                                        div().w_full().h(px(17.5)).into_any_element()
                                    } else {
                                        let runs = build_search_highlight_runs(
                                            &line,
                                            &query_lower,
                                            &note_font,
                                            p.primary_text,
                                            highlight_bg,
                                        );
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(px(12.5))
                                            .line_height(px(17.5))
                                            .child(
                                                StyledText::new(SharedString::from(line))
                                                    .with_runs(runs),
                                            )
                                            .into_any_element()
                                    }
                                }))
                                .into_any_element()
                        };

                        let entity = entity.clone();
                        div()
                            .id(SharedString::from(format!("rn_search_item_{idx}")))
                            .w_full()
                            .px(px(12.0))
                            .py(px(9.0))
                            .rounded(px(8.0))
                            .bg(if is_selected { card_hover_bg } else { card_bg })
                            .border_1()
                            .border_color(if is_selected {
                                card_selected_border
                            } else {
                                divider_border
                            })
                            .cursor_pointer()
                            .hover(move |s| s.bg(card_hover_bg))
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |app, cx| {
                                    app.select_search_result(idx, window, cx);
                                });
                            })
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .font(ui_font(false))
                                            .text_size(px(11.0))
                                            .text_color(p.muted_text)
                                            .child(format!("#{} · {rel_time}", idx + 1)),
                                    )
                                    .when(is_current, |el| {
                                        el.child(
                                            div()
                                                .font(ui_font(true))
                                                .text_size(px(10.5))
                                                .text_color(p.secondary_text)
                                                .child("Current"),
                                        )
                                    }),
                            )
                            .child(preview_el)
                    }))
                    .into_any_element()
            };

            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .h(px(36.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .bg(wash_bg)
                        .border_1()
                        .border_color(divider_border)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(GlassIcon::new(GlassIconKind::Search, p.muted_text).size(px(14.0)))
                        .child(div().flex_1().min_w_0().child(self.search_input.clone()))
                        .child(
                            div()
                                .font(ui_font(false))
                                .text_size(px(11.0))
                                .text_color(p.muted_text)
                                .child(count_label),
                        )
                        .child(
                            GlassIconButton::new("btn_close_search", GlassIconKind::Close, p)
                                .size(26.0)
                                .icon_size(13.0)
                                .tooltip("Close Search (Esc)")
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |app, cx| {
                                            app.close_search(true, window, cx);
                                        });
                                    }
                                }),
                        ),
                )
                .child(results_body)
                .into_any_element()
        });

        let top_bar = show_top.then(|| {
            let has_backdrop = top_backdrop_img.is_some();
            div()
                .id(if docked { "rn_top_chrome" } else { "rn_top_overlay" })
                .w_full()
                .h(px(TOP_BAR_HEIGHT))
                .when(!docked, |el| {
                    el.absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .overflow_hidden()
                        .border_b_1()
                        .border_color(divider_border)
                        .occlude()
                        .cursor_default()
                        .when_some(top_backdrop_img, |el, img| {
                            el.child(render_blurred_backdrop_layer(img))
                        })
                })
                .child(
                    div()
                        .relative()
                        .size_full()
                        .px(px(14.0))
                        .when(!docked, |el| {
                            el.bg(if has_backdrop { wash_bg } else { fallback_bg })
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            GlassIconButton::new("btn_search", GlassIconKind::Search, p)
                                .size(TOP_BAR_BUTTON_SIZE)
                                .active(self.search_open)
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
                        .child(
                            div()
                                .id("rn_top_drag_zone")
                                .flex_1()
                                .mt(px(RESIZE_EDGE_THICKNESS))
                                .h(px(TOP_BAR_HEIGHT - RESIZE_EDGE_THICKNESS))
                                .window_control_area(WindowControlArea::Drag),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    GlassIconButton::new("btn_grid", GlassIconKind::Grid, p)
                                        .size(TOP_BAR_BUTTON_SIZE)
                                        .tooltip(format!(
                                            "At-a-Glance Grid ({})",
                                            self.config.keybinds.toggle_grid_view
                                        ))
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, window, cx| {
                                                entity.update(cx, |app, cx| {
                                                    app.enter_grid_mode(window, cx)
                                                });
                                            }
                                        }),
                                )
                                .child(
                                    GlassIconButton::new("btn_pin", GlassIconKind::Pin, p)
                                        .size(TOP_BAR_BUTTON_SIZE)
                                        .active(self.config.always_on_top)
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
                                        .tooltip(format!(
                                            "Settings ({})",
                                            self.config.keybinds.open_settings
                                        ))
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
                                        .tooltip(hide_tip)
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, window, cx| {
                                                entity.update(cx, |app, cx| {
                                                    if app.config.always_on_top {
                                                        app.show_toast(
                                                            "Pinned on top — unpin to hide",
                                                        );
                                                    } else {
                                                        app.hide_to_tray(window, cx);
                                                    }
                                                    cx.notify();
                                                });
                                            }
                                        }),
                                ),
                        ),
                )
        });

        let bottom_bar = show_bottom.then(|| {
            let has_backdrop = bottom_backdrop_img.is_some();
            div()
                .id(if docked { "rn_bottom_chrome" } else { "rn_bottom_overlay" })
                .w_full()
                .h(px(BOTTOM_BAR_HEIGHT))
                .when(!docked, |el| {
                    el.absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .overflow_hidden()
                        .border_t_1()
                        .border_color(divider_border)
                        .occlude()
                        .cursor_default()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when_some(bottom_backdrop_img, |el, img| {
                            el.child(render_blurred_backdrop_layer(img))
                        })
                })
                .child(
                    div()
                        .relative()
                        .size_full()
                        .pl(px(12.0))
                        .pr(px(if docked { 12.0 } else { 18.0 }))
                        .when(!docked, |el| {
                            el.bg(if has_backdrop { wash_bg } else { fallback_bg })
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    GlassIconButton::new("nav_prev", GlassIconKind::ChevronLeft, p)
                                        .size(BOTTOM_BAR_BUTTON_SIZE)
                                        .tooltip(format!(
                                            "Previous Note ({})",
                                            self.config.keybinds.prev_note
                                        ))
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
                                        .text_color(p.secondary_text)
                                        .child(format!("{} / {}", active_idx + 1, total)),
                                )
                                .child(
                                    GlassIconButton::new("nav_next", GlassIconKind::ChevronRight, p)
                                        .size(BOTTOM_BAR_BUTTON_SIZE)
                                        .tooltip(format!(
                                            "Next Note ({})",
                                            self.config.keybinds.next_note
                                        ))
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, window, cx| {
                                                entity.update(cx, |app, cx| {
                                                    app.step_note_horizontal(1, window, cx);
                                                });
                                            }
                                        }),
                                )
                                .child(div().w(px(1.0)).h(px(16.0)).mx(px(3.0)).bg(divider_border))
                                .child(
                                    GlassIconButton::new("btn_copy", GlassIconKind::Copy, p)
                                        .size(BOTTOM_BAR_BUTTON_SIZE)
                                        .tooltip(format!(
                                            "Copy Note ({})",
                                            self.config.keybinds.copy_note
                                        ))
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, window, cx| {
                                                entity.update(cx, |app, cx| {
                                                    app.execute_in_app_action(
                                                        InAppAction::CopyNote,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }
                                        }),
                                )
                                .child(
                                    GlassIconButton::new(
                                        "btn_note_appearance",
                                        GlassIconKind::Layers,
                                        p,
                                    )
                                    .size(BOTTOM_BAR_BUTTON_SIZE)
                                    .active(note_appearance_open)
                                    .tooltip("Note Appearance")
                                    .on_click({
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |app, cx| {
                                                app.open_note_appearance_window_for_active(
                                                    window, cx,
                                                );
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
                                        .text_color(p.muted_text)
                                        .child(format!("{words}w · {chars}c")),
                                )
                                .child(
                                    GlassIconButton::new("btn_new", GlassIconKind::Plus, p)
                                        .size(BOTTOM_BAR_BUTTON_SIZE)
                                        .tooltip(format!(
                                            "New Note ({})",
                                            self.config.keybinds.new_note
                                        ))
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, window, cx| {
                                                entity.update(cx, |app, cx| {
                                                    app.create_and_focus_new_note(window, cx);
                                                });
                                            }
                                        }),
                                )
                                .when(has_undo, |el| {
                                    el.child(
                                        GlassIconButton::new(
                                            "nav_undo_del",
                                            GlassIconKind::Undo,
                                            p,
                                        )
                                        .size(BOTTOM_BAR_BUTTON_SIZE)
                                        .tooltip("Restore Last Deleted Note")
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, window, cx| {
                                                entity.update(cx, |app, cx| {
                                                    app.restore_last_deleted_note(window, cx);
                                                });
                                            }
                                        }),
                                    )
                                })
                                .child(
                                    GlassIconButton::new("nav_del", GlassIconKind::Trash, p)
                                        .size(BOTTOM_BAR_BUTTON_SIZE)
                                        .danger(true)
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
                        ),
                )
        });

        let resize_handle = |id: &'static str, edge: ResizeEdge| {
            let base = div().id(id).absolute().cursor(edge.cursor_style()).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.start_resize_drag(edge, window, cx);
                }),
            );
            match edge {
                ResizeEdge::North => base
                    .top_0()
                    .left(px(RESIZE_CORNER_SIZE))
                    .right(px(RESIZE_CORNER_SIZE))
                    .h(px(RESIZE_EDGE_THICKNESS)),
                ResizeEdge::South => base
                    .bottom_0()
                    .left(px(RESIZE_CORNER_SIZE))
                    .right(px(RESIZE_CORNER_SIZE))
                    .h(px(RESIZE_EDGE_THICKNESS)),
                ResizeEdge::West => base
                    .left_0()
                    .top(px(RESIZE_CORNER_SIZE))
                    .bottom(px(RESIZE_CORNER_SIZE))
                    .w(px(RESIZE_EDGE_THICKNESS)),
                ResizeEdge::East => base
                    .right_0()
                    .top(px(RESIZE_CORNER_SIZE))
                    .bottom(px(RESIZE_CORNER_SIZE))
                    .w(px(RESIZE_EDGE_THICKNESS)),
                ResizeEdge::NorthWest => base.top_0().left_0().size(px(RESIZE_CORNER_SIZE)),
                ResizeEdge::NorthEast => base.top_0().right_0().size(px(RESIZE_CORNER_SIZE)),
                ResizeEdge::SouthWest => base.bottom_0().left_0().size(px(RESIZE_CORNER_SIZE)),
                ResizeEdge::SouthEast => base.bottom_0().right_0().size(px(RESIZE_CORNER_SIZE)),
            }
        };

        let resize_handles = [
            resize_handle("rn_resize_n", ResizeEdge::North),
            resize_handle("rn_resize_s", ResizeEdge::South),
            resize_handle("rn_resize_w", ResizeEdge::West),
            resize_handle("rn_resize_e", ResizeEdge::East),
            resize_handle("rn_resize_nw", ResizeEdge::NorthWest),
            resize_handle("rn_resize_ne", ResizeEdge::NorthEast),
            resize_handle("rn_resize_sw", ResizeEdge::SouthWest),
            resize_handle("rn_resize_se", ResizeEdge::SouthEast),
        ];

        let note_body = div()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(docked, |el| {
                el.flex_1()
                    .min_h_0()
                    .px(px(NOTE_CONTENT_PADDING))
                    .py(px(12.0))
            })
            .when(!docked, |el| el.size_full().p(px(NOTE_CONTENT_PADDING)))
            .child(if let Some(search_view) = inline_search_view {
                search_view
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .left(px(slide_x))
                    .child(self.editor.clone())
                    .into_any_element()
            });

        if docked {
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .when_some(top_bar, |el, bar| el.child(bar))
                .child(note_body)
                .when_some(bottom_bar, |el, bar| el.child(bar))
                .children(resize_handles)
                .into_any_element()
        } else {
            div()
                .relative()
                .size_full()
                .child(note_body)
                .when_some(top_bar, |el, bar| el.child(bar))
                .when_some(bottom_bar, |el, bar| el.child(bar))
                .children(resize_handles)
                .into_any_element()
        }
    }

    fn ensure_grid_preview_cache(&mut self) {
        let card_h = self.glance_card_size_logical[1].max(160.0);
        let desired_key = GridPreviewCacheKey {
            notes_version: self.notes_version,
            theme_version: self.theme_version,
            markdown_highlighting: self.config.markdown_highlighting,
            windows_is_light: self.windows_is_light,
            card_h_bits: card_h.to_bits(),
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
                let note_style = self.config.effective_glass_style_for_note(
                    Some(note.filename.as_str()),
                    self.windows_is_light,
                );
                let note_palette = note_style.palette();
                let note_font = self
                    .config
                    .effective_editor_font_for_note(Some(note.filename.as_str()));
                let note_font_size = self
                    .config
                    .effective_editor_font_size_for_note(Some(note.filename.as_str()));
                let max_lines =
                    ((card_h / (note_font_size * 1.2)).ceil() as usize).clamp(12, 80);
                let raw_lines = note.preview_lines(max_lines);
                let joined = raw_lines.join("\n");
                let styled = build_markdown_lines(
                    &joined,
                    note_font,
                    note_font_size,
                    &note_palette,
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
        _style: &GlassStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_grid_preview_cache();

        let state = self.build_glance_card_state(self.glance_main_card_idx);
        let entity = cx.entity().clone();
        let main_win = window.window_handle();
        let on_action: Rc<dyn Fn(GlanceAction, &mut App)> =
            Rc::new(move |action, cx| {
                let entity = entity.clone();
                let main_win = main_win;
                cx.defer(move |cx| {
                    let _ = main_win.update(cx, |_, win, cx| {
                        entity.update(cx, |app, cx| {
                            app.handle_glance_action(action, win, cx);
                        });
                    });
                });
            });

        render_glance_card_surface(
            &state,
            TOP_BAR_HEIGHT,
            BOTTOM_BAR_HEIGHT,
            on_action,
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_search_highlight_runs, chrome_overlay_colors, chrome_overlay_tint_rgb,
        compute_chrome_hover, compute_chrome_strip_capture_rects, compute_grid_card_motion,
        compute_resize_rect, notes::Note, rgba_u8, search_matching_note_indices, Duration,
        GlassStyle, GlassTintPreset, GridAnimPhase, GridCloseAction, GridLayout, RapidNotesApp,
        ResizeEdge, BOTTOM_BAR_HEIGHT, GRID_CARD_GAP, GRID_FLYOUT_CLOSE_SECS,
        GRID_FLYOUT_MAX_STAGGER_SECS, GRID_FLYOUT_OPEN_SECS, GRID_OUTER_PAD, TOP_BAR_HEIGHT,
        WINDOW_MAX_HEIGHT, WINDOW_MAX_WIDTH, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH,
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
        assert!((p1[0] - (p0[0] + 580.0 + GRID_CARD_GAP)).abs() < 0.01);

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
            close_action: GridCloseAction::KeepActive,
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

    #[test]
    fn test_compute_chrome_hover_edge_trigger_hysteresis_and_bounds() {
        let h = 440.0;
        // Hidden initially: only triggers in the edge padding strip.
        assert_eq!(compute_chrome_hover(8.0, h, false, false), (true, false));
        assert_eq!(compute_chrome_hover(16.0, h, false, false), (true, false));
        // Line 1 / interior text area does not accidentally open top bar.
        assert_eq!(compute_chrome_hover(24.0, h, false, false), (false, false));
        assert_eq!(compute_chrome_hover(220.0, h, false, false), (false, false));
        // Last line area does not accidentally open bottom bar; bottom edge strip does.
        assert_eq!(compute_chrome_hover(h - 24.0, h, false, false), (false, false));
        assert_eq!(compute_chrome_hover(h - 16.0, h, false, false), (false, true));
        assert_eq!(compute_chrome_hover(h, h, false, false), (false, true));

        // Hysteresis keeps open across full overlay height + 4px margin once open.
        assert_eq!(
            compute_chrome_hover(TOP_BAR_HEIGHT + 4.0, h, true, false),
            (true, false)
        );
        assert_eq!(
            compute_chrome_hover(TOP_BAR_HEIGHT + 5.0, h, true, false),
            (false, false)
        );
        assert_eq!(
            compute_chrome_hover(h - BOTTOM_BAR_HEIGHT - 4.0, h, false, true),
            (false, true)
        );
        assert_eq!(
            compute_chrome_hover(h - BOTTOM_BAR_HEIGHT - 5.0, h, false, true),
            (false, false)
        );

        // Out-of-bounds pointer exits both.
        assert_eq!(compute_chrome_hover(-1.0, h, true, false), (false, false));
        assert_eq!(compute_chrome_hover(h + 1.0, h, false, true), (false, false));

        // Tiny viewport prevents both bars from claiming active simultaneously.
        let tiny_h = 80.0;
        assert_eq!(compute_chrome_hover(10.0, tiny_h, true, true), (true, false));
        assert_eq!(compute_chrome_hover(70.0, tiny_h, true, true), (false, true));
    }

    #[test]
    fn test_chrome_overlay_colors_tint_and_alpha() {
        let dark = GlassStyle::new(GlassTintPreset::Dark, 0.72, false);
        let [dr, dg, db] = chrome_overlay_tint_rgb(&dark);
        assert_eq!((dr, dg, db), (28, 28, 28));
        let (dark_wash, dark_fallback, dark_border) = chrome_overlay_colors(&dark);
        assert!(dark_wash.a > 0.30 && dark_wash.a < 0.50);
        assert!(dark_fallback.a > 0.70 && dark_fallback.a < 0.85);
        assert!(dark_border.a > 0.15 && dark_border.a < 0.30);

        let light = GlassStyle::new(GlassTintPreset::Light, 0.72, true);
        let [lr, lg, lb] = chrome_overlay_tint_rgb(&light);
        assert_eq!((lr, lg, lb), (246, 246, 246));
        let (light_wash, light_fallback, light_border) = chrome_overlay_colors(&light);
        assert!(light_wash.a > 0.30 && light_wash.a < 0.50);
        assert!(light_fallback.a > 0.70 && light_fallback.a < 0.85);
        assert!(light_border.a > 0.10 && light_border.a < 0.25);
        assert_ne!(dark_wash, light_wash);

        let custom = GlassStyle::new(GlassTintPreset::Dark, 0.72, false)
            .with_custom_tint_rgb(Some([40, 120, 80]));
        assert_eq!(chrome_overlay_tint_rgb(&custom), [40, 120, 80]);
    }

    #[test]
    fn test_compute_chrome_strip_capture_rects_inset_and_bleed() {
        let win_rect = [100, 200, 700, 640];
        let (top_cap, top_crop) = compute_chrome_strip_capture_rects(win_rect, true, 44.0, 1.0);
        assert_eq!(top_crop, [103, 203, 697, 244]);
        assert_eq!(top_cap, [103, 203, 697, 256]);
        assert!(top_cap[3] > top_crop[3] && top_cap[3] < win_rect[3]);

        let (bot_cap, bot_crop) = compute_chrome_strip_capture_rects(win_rect, false, 42.0, 1.5);
        assert_eq!(bot_crop, [105, 577, 695, 635]);
        assert_eq!(bot_cap, [105, 559, 695, 635]);
        assert!(bot_cap[1] < bot_crop[1] && bot_cap[1] > win_rect[1]);
    }

    #[test]
    fn test_should_auto_center_delay_and_guards() {
        assert!(!RapidNotesApp::should_auto_center(
            false,
            60,
            false,
            Some(Duration::from_secs(120))
        ));
        assert!(!RapidNotesApp::should_auto_center(
            true,
            60,
            true,
            Some(Duration::from_secs(120))
        ));
        assert!(!RapidNotesApp::should_auto_center(true, 60, false, None));
        assert!(!RapidNotesApp::should_auto_center(
            true,
            60,
            false,
            Some(Duration::from_secs(59))
        ));
        assert!(RapidNotesApp::should_auto_center(
            true,
            60,
            false,
            Some(Duration::from_secs(60))
        ));
        assert!(RapidNotesApp::should_auto_center(
            true,
            15,
            false,
            Some(Duration::from_secs(30))
        ));
    }

    #[test]
    fn test_compute_resize_rect_all_edges_and_corners() {
        // 1.0x scale: 580x440 starting at (100, 120) -> [100, 120, 680, 560]
        let rect = [100, 120, 680, 560];
        let size_l = [580.0, 440.0];

        // East-only drag (+40px X, +90px Y ignored)
        let (sz, pos, px_sz) =
            compute_resize_rect(ResizeEdge::East, rect, size_l, [680, 300], [720, 390], 1.0);
        assert_eq!(sz, [620.0, 440.0]);
        assert_eq!(pos, [100, 120]);
        assert_eq!(px_sz, [620, 440]);

        // South-only drag (+90px X ignored, +50px Y)
        let (sz, pos, px_sz) =
            compute_resize_rect(ResizeEdge::South, rect, size_l, [300, 560], [390, 610], 1.0);
        assert_eq!(sz, [580.0, 490.0]);
        assert_eq!(pos, [100, 120]);
        assert_eq!(px_sz, [580, 490]);

        // West-only drag (-40px X widens and shifts left while pinning right=680), clamped to min
        let (sz, pos, _) =
            compute_resize_rect(ResizeEdge::West, rect, size_l, [100, 300], [60, 340], 1.0);
        assert_eq!(sz, [620.0, 440.0]);
        assert_eq!(pos, [60, 120]);
        assert_eq!(pos[0] + sz[0] as i32, rect[2]);

        let (sz_min, pos_min, _) = compute_resize_rect(
            ResizeEdge::West,
            rect,
            size_l,
            [100, 300],
            [900, 300],
            1.0,
        );
        assert_eq!(sz_min, [WINDOW_MIN_WIDTH, 440.0]);
        assert_eq!(pos_min, [680 - WINDOW_MIN_WIDTH as i32, 120]);

        // North-only drag (+30px Y shrinks and shifts top while pinning bottom=560), clamped to min
        let (sz, pos, _) =
            compute_resize_rect(ResizeEdge::North, rect, size_l, [300, 120], [380, 150], 1.0);
        assert_eq!(sz, [580.0, 410.0]);
        assert_eq!(pos, [100, 150]);
        assert_eq!(pos[1] + sz[1] as i32, rect[3]);

        let (sz_n_min, pos_n_min, _) = compute_resize_rect(
            ResizeEdge::North,
            rect,
            size_l,
            [300, 120],
            [300, 900],
            1.0,
        );
        assert_eq!(sz_n_min, [580.0, WINDOW_MIN_HEIGHT]);
        assert_eq!(pos_n_min, [100, 560 - WINDOW_MIN_HEIGHT as i32]);

        // NorthWest & SouthEast corners with 1.5x HiDPI scale
        let rect_hidpi = [150, 180, 1020, 840]; // 580*1.5=870, 440*1.5=660
        let (sz_nw, pos_nw, px_nw) = compute_resize_rect(
            ResizeEdge::NorthWest,
            rect_hidpi,
            size_l,
            [150, 180],
            [120, 150], // -30px / 1.5 = -20 logical each axis -> 600x460
            1.5,
        );
        assert_eq!(sz_nw, [600.0, 460.0]);
        assert_eq!(px_nw, [900, 690]);
        assert_eq!(pos_nw, [1020 - 900, 840 - 690]);

        let (sz_se_max, pos_se_max, _) = compute_resize_rect(
            ResizeEdge::SouthEast,
            rect_hidpi,
            size_l,
            [1020, 840],
            [4000, 4000],
            1.5,
        );
        assert_eq!(sz_se_max, [WINDOW_MAX_WIDTH, WINDOW_MAX_HEIGHT]);
        assert_eq!(pos_se_max, [150, 180]);

        // Non-zero Win32 frame overhead: 580x440 logical client inside [100, 120, 696, 576] (16px border overhead)
        let framed_rect = [100, 120, 696, 576];
        let (sz_w0, pos_w0, px_w0) =
            compute_resize_rect(ResizeEdge::West, framed_rect, size_l, [100, 300], [100, 300], 1.0);
        assert_eq!(sz_w0, size_l);
        assert_eq!(pos_w0, [100, 120]);
        assert_eq!(px_w0, [596, 456]);

        let (sz_w1, pos_w1, px_w1) =
            compute_resize_rect(ResizeEdge::West, framed_rect, size_l, [100, 300], [60, 300], 1.0);
        assert_eq!(sz_w1, [620.0, 440.0]);
        assert_eq!(pos_w1, [60, 120]);
        assert_eq!(px_w1, [636, 456]);
        assert_eq!(pos_w1[0] + px_w1[0], framed_rect[2]);
    }

    #[test]
    fn test_search_matching_note_indices_and_highlight_runs() {
        let notes = vec![
            Note {
                filename: "n1.md".to_string(),
                content: "First note\nCoffee beans".to_string(),
                modified_epoch: 0,
                dirty: false,
            },
            Note {
                filename: "n2.md".to_string(),
                content: "Second note\nGroceries".to_string(),
                modified_epoch: 0,
                dirty: false,
            },
            Note {
                filename: "n3.md".to_string(),
                content: "COFFEE recipe — café".to_string(),
                modified_epoch: 0,
                dirty: false,
            },
        ];

        assert_eq!(search_matching_note_indices(&notes, ""), vec![0, 1, 2]);
        assert_eq!(search_matching_note_indices(&notes, "   "), vec![0, 1, 2]);
        assert_eq!(search_matching_note_indices(&notes, "coffee"), vec![0, 2]);
        assert_eq!(search_matching_note_indices(&notes, "missing"), Vec::<usize>::new());

        let base = rgba_u8(240, 240, 240, 255);
        let hl = rgba_u8(255, 255, 255, 42);
        let line = "Drink Coffee and coffee — café";
        let runs = build_search_highlight_runs(line, "coffee", "Courier New", base, hl);
        let total_len: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total_len, line.len());
        assert_eq!(runs.len(), 5);
        assert_eq!(runs[1].background_color, Some(hl));
        assert_eq!(runs[3].background_color, Some(hl));
        assert_eq!(runs[0].background_color, None);
    }
}
