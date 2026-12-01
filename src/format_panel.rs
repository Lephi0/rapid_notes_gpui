use crate::config::Keybinds;
use crate::markdown::{BlockFormat, InlineFormat, SelectionFormatState};
use gpui::{
    AnyElement, App, Bounds, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    PathBuilder, Point, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    fill, point, prelude::FluentBuilder as _, px, size,
};
use gpui_glass_ui::{GlassPalette, ui_font, with_alpha};
use std::rc::Rc;

const MENU_PAD: f32 = 5.0;
const ROW_HEIGHT: f32 = 26.0;
const ROW_GAP: f32 = 1.0;
const DIVIDER_HEIGHT: f32 = 9.0;
const ROW_COUNT: usize = 14;
const DIVIDER_COUNT: usize = 2;

pub const CONTEXT_MENU_WIDTH: f32 = 248.0;
pub const CONTEXT_MENU_HEIGHT: f32 = compute_context_menu_height();

/// Computes the exact logical height for the 14-item, 2-divider vertical editor context menu.
pub const fn compute_context_menu_height() -> f32 {
    let total_entries = ROW_COUNT + DIVIDER_COUNT;
    let total_gaps = total_entries - 1;
    MENU_PAD * 2.0
        + (ROW_COUNT as f32) * ROW_HEIGHT
        + (DIVIDER_COUNT as f32) * DIVIDER_HEIGHT
        + (total_gaps as f32) * ROW_GAP
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatPanelAction {
    Inline(InlineFormat),
    Block(BlockFormat),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorContextAction {
    Copy,
    Cut,
    Paste,
    Format(FormatPanelAction),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContextMenuKeybinds {
    pub bold: Option<String>,
    pub italic: Option<String>,
    pub inline_code: Option<String>,
    pub checklist: Option<String>,
}

fn non_empty_shortcut(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

impl ContextMenuKeybinds {
    /// Extracts displayable shortcut strings from the active `Keybinds` configuration.
    pub fn from_keybinds(kb: &Keybinds) -> Self {
        Self {
            bold: non_empty_shortcut(&kb.format_bold),
            italic: non_empty_shortcut(&kb.format_italic),
            inline_code: non_empty_shortcut(&kb.format_code),
            checklist: non_empty_shortcut(&kb.toggle_checklist),
        }
    }
}

#[derive(Clone, Copy)]
enum MenuIconKind {
    Copy,
    Cut,
    Paste,
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
    Heading(u8),
    BulletList,
    NumberedList,
    Checklist,
    Blockquote,
}

fn stroke_line(
    window: &mut Window,
    p0: Point<gpui::Pixels>,
    p1: Point<gpui::Pixels>,
    width: f32,
    color: Hsla,
) {
    let mut pb = PathBuilder::stroke(px(width));
    pb.move_to(p0);
    pb.line_to(p1);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn stroke_rect(window: &mut Window, rect: Bounds<gpui::Pixels>, width: f32, color: Hsla) {
    let l = rect.left();
    let r = rect.right();
    let t = rect.top();
    let b = rect.bottom();
    let mut pb = PathBuilder::stroke(px(width));
    pb.add_polygon(&[point(l, t), point(r, t), point(r, b), point(l, b)], true);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn stroke_circle(
    window: &mut Window,
    center: Point<gpui::Pixels>,
    radius: f32,
    width: f32,
    color: Hsla,
) {
    let segments = 14;
    let mut pts = Vec::with_capacity(segments);
    for i in 0..segments {
        let ang = (i as f32) * std::f32::consts::TAU / (segments as f32);
        pts.push(point(
            center.x + px(ang.cos() * radius),
            center.y + px(ang.sin() * radius),
        ));
    }
    let mut pb = PathBuilder::stroke(px(width));
    pb.add_polygon(&pts, true);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn fill_circle(
    window: &mut Window,
    center: Point<gpui::Pixels>,
    radius: f32,
    color: Hsla,
) {
    let segments = 12;
    let mut pts = Vec::with_capacity(segments);
    for i in 0..segments {
        let ang = (i as f32) * std::f32::consts::TAU / (segments as f32);
        pts.push(point(
            center.x + px(ang.cos() * radius),
            center.y + px(ang.sin() * radius),
        ));
    }
    let mut pb = PathBuilder::fill();
    pb.add_polygon(&pts, true);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn canvas_icon(kind: MenuIconKind, color: Hsla) -> AnyElement {
    canvas(
        move |_, _, _| {},
        move |rect, _, window, _| {
            let c = rect.center();
            let rw = f32::from(rect.size.width);
            let rh = f32::from(rect.size.height);
            let s = (rw.min(rh) / 14.0).max(0.5);
            let pt = |dx: f32, dy: f32| point(c.x + px(dx * s), c.y + px(dy * s));

            match kind {
                MenuIconKind::Copy => {
                    let back = Bounds::new(pt(-2.0, -4.6), size(px(6.6 * s), px(7.6 * s)));
                    let front = Bounds::new(pt(-4.6, -2.0), size(px(6.6 * s), px(7.6 * s)));
                    stroke_rect(window, back, 1.25 * s, color);
                    window.paint_quad(fill(front, with_alpha(color, 0.16)));
                    stroke_rect(window, front, 1.25 * s, color);
                }
                MenuIconKind::Cut => {
                    stroke_circle(window, pt(-2.8, 3.2), 1.9 * s, 1.25 * s, color);
                    stroke_circle(window, pt(2.8, 3.2), 1.9 * s, 1.25 * s, color);
                    stroke_line(window, pt(-1.7, 1.7), pt(3.2, -4.4), 1.3 * s, color);
                    stroke_line(window, pt(1.7, 1.7), pt(-3.2, -4.4), 1.3 * s, color);
                }
                MenuIconKind::Paste => {
                    let board = Bounds::new(pt(-4.2, -3.4), size(px(8.4 * s), px(9.0 * s)));
                    stroke_rect(window, board, 1.25 * s, color);
                    let clip = Bounds::new(pt(-2.1, -5.0), size(px(4.2 * s), px(2.2 * s)));
                    stroke_rect(window, clip, 1.2 * s, color);
                    stroke_line(window, pt(-2.2, -0.2), pt(2.2, -0.2), 1.2 * s, color);
                    stroke_line(window, pt(-2.2, 2.3), pt(1.6, 2.3), 1.2 * s, color);
                }
                MenuIconKind::Italic => {
                    stroke_line(window, pt(-0.8, -4.2), pt(3.2, -4.2), 1.4 * s, color);
                    stroke_line(window, pt(1.3, -4.2), pt(-1.3, 4.2), 1.45 * s, color);
                    stroke_line(window, pt(-3.2, 4.2), pt(0.8, 4.2), 1.4 * s, color);
                }
                MenuIconKind::InlineCode => {
                    let mut left = PathBuilder::stroke(px(1.35 * s));
                    left.move_to(pt(-1.7, -3.2));
                    left.line_to(pt(-4.8, 0.0));
                    left.line_to(pt(-1.7, 3.2));
                    if let Ok(path) = left.build() {
                        window.paint_path(path, color);
                    }
                    let mut right = PathBuilder::stroke(px(1.35 * s));
                    right.move_to(pt(1.7, -3.2));
                    right.line_to(pt(4.8, 0.0));
                    right.line_to(pt(1.7, 3.2));
                    if let Ok(path) = right.build() {
                        window.paint_path(path, color);
                    }
                }
                MenuIconKind::BulletList => {
                    for dy in [-3.4_f32, 0.0, 3.4] {
                        fill_circle(window, pt(-4.2, dy), 1.05 * s, color);
                        stroke_line(window, pt(-1.4, dy), pt(4.8, dy), 1.35 * s, color);
                    }
                }
                MenuIconKind::NumberedList => {
                    stroke_line(window, pt(-4.2, -4.4), pt(-4.2, -2.2), 1.2 * s, color);
                    stroke_line(window, pt(-5.0, -0.8), pt(-3.4, -0.8), 1.15 * s, color);
                    stroke_line(window, pt(-5.0, 0.8), pt(-3.4, 0.8), 1.15 * s, color);
                    stroke_line(window, pt(-5.0, 3.4), pt(-3.4, 3.4), 1.15 * s, color);
                    for dy in [-3.4_f32, 0.0, 3.4] {
                        stroke_line(window, pt(-1.2, dy), pt(4.8, dy), 1.35 * s, color);
                    }
                }
                MenuIconKind::Checklist => {
                    let box_bounds = Bounds::new(pt(-5.2, -3.2), size(px(6.4 * s), px(6.4 * s)));
                    let mut quad = fill(box_bounds, gpui::transparent_black());
                    quad.corner_radii = px(1.5 * s).into();
                    quad.border_widths = px(1.25 * s).into();
                    quad.border_color = color;
                    window.paint_quad(quad);

                    let mut check = PathBuilder::stroke(px(1.3 * s));
                    check.move_to(pt(-3.8, 0.1));
                    check.line_to(pt(-2.5, 1.5));
                    check.line_to(pt(-0.3, -1.3));
                    if let Ok(path) = check.build() {
                        window.paint_path(path, color);
                    }

                    stroke_line(window, pt(2.4, -1.6), pt(5.4, -1.6), 1.35 * s, color);
                    stroke_line(window, pt(2.4, 1.6), pt(4.6, 1.6), 1.35 * s, color);
                }
                MenuIconKind::Blockquote => {
                    stroke_line(window, pt(-4.4, -4.2), pt(-4.4, 4.2), 2.0 * s, color);
                    stroke_line(window, pt(-1.2, -3.2), pt(4.8, -3.2), 1.35 * s, color);
                    stroke_line(window, pt(-1.2, 0.0), pt(4.8, 0.0), 1.35 * s, color);
                    stroke_line(window, pt(-1.2, 3.2), pt(3.2, 3.2), 1.35 * s, color);
                }
                MenuIconKind::Bold | MenuIconKind::Strikethrough | MenuIconKind::Heading(_) => {}
            }
        },
    )
    .size(px(14.0))
    .flex_shrink_0()
    .into_any_element()
}

fn render_menu_icon(kind: MenuIconKind, color: Hsla) -> AnyElement {
    match kind {
        MenuIconKind::Bold => div()
            .font(ui_font(true))
            .text_size(px(12.0))
            .text_color(color)
            .child("B")
            .into_any_element(),
        MenuIconKind::Strikethrough => div()
            .relative()
            .w(px(14.0))
            .h(px(14.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .font(ui_font(false))
                    .text_size(px(12.0))
                    .text_color(color)
                    .child("S"),
            )
            .child(
                div()
                    .absolute()
                    .left(px(1.5))
                    .right(px(1.5))
                    .top(px(6.5))
                    .h(px(1.2))
                    .bg(color),
            )
            .into_any_element(),
        MenuIconKind::Heading(level) => div()
            .font(ui_font(true))
            .text_size(px(10.5))
            .text_color(color)
            .child(format!("H{level}"))
            .into_any_element(),
        other => canvas_icon(other, color),
    }
}

struct MenuRowSpec {
    id: &'static str,
    label: &'static str,
    icon: MenuIconKind,
    shortcut: Option<String>,
    active: bool,
    enabled: bool,
    action: EditorContextAction,
}

fn render_menu_row(
    spec: MenuRowSpec,
    palette: GlassPalette,
    on_action: Rc<dyn Fn(EditorContextAction, &mut Window, &mut App)>,
) -> AnyElement {
    let disabled_fg = with_alpha(palette.muted_text, 0.45);
    let (icon_fg, label_fg, shortcut_fg, bg) = if !spec.enabled {
        (disabled_fg, disabled_fg, disabled_fg, gpui::transparent_black())
    } else if spec.active {
        let active_bg = with_alpha(palette.accent_fill, if palette.is_light { 0.16 } else { 0.24 });
        (
            palette.accent_fill,
            palette.primary_text,
            palette.muted_text,
            active_bg,
        )
    } else {
        (
            palette.secondary_text,
            palette.primary_text,
            palette.muted_text,
            gpui::transparent_black(),
        )
    };

    let hover_bg = if spec.active {
        with_alpha(palette.accent_fill, if palette.is_light { 0.24 } else { 0.32 })
    } else {
        palette.icon_button_hover_fill
    };
    let pressed_bg = palette.icon_button_pressed_fill;
    let action = spec.action;
    let enabled = spec.enabled;

    div()
        .id(SharedString::from(spec.id))
        .w_full()
        .h(px(ROW_HEIGHT))
        .px(px(10.0))
        .flex()
        .items_center()
        .flex_shrink_0()
        .rounded(px(6.0))
        .bg(bg)
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(pressed_bg))
        })
        .when(!enabled, |el| el.cursor_default())
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            if enabled {
                on_action(action, window, cx);
            }
        })
        .child(
            div()
                .w(px(18.0))
                .h(px(14.0))
                .mr(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(render_menu_icon(spec.icon, icon_fg)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font(ui_font(false))
                .text_size(px(12.5))
                .text_color(label_fg)
                .child(spec.label),
        )
        .when_some(spec.shortcut, |el, shortcut| {
            el.child(
                div()
                    .ml(px(12.0))
                    .flex_shrink_0()
                    .font(ui_font(false))
                    .text_size(px(10.5))
                    .text_color(shortcut_fg)
                    .child(shortcut),
            )
        })
        .into_any_element()
}

fn menu_divider(palette: GlassPalette) -> AnyElement {
    div()
        .w_full()
        .h(px(DIVIDER_HEIGHT))
        .px(px(6.0))
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(div().w_full().h(px(1.0)).bg(palette.control_stroke))
        .into_any_element()
}

/// Renders the vertical Acrylic editor right-click context menu contents.
pub fn render_editor_context_menu_contents(
    format_state: SelectionFormatState,
    has_selection: bool,
    can_paste: bool,
    keybinds: &ContextMenuKeybinds,
    palette: GlassPalette,
    on_action: impl Fn(EditorContextAction, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let cb: Rc<dyn Fn(EditorContextAction, &mut Window, &mut App)> = Rc::new(on_action);

    let clipboard_rows = [
        MenuRowSpec {
            id: "ctx_copy",
            label: "Copy",
            icon: MenuIconKind::Copy,
            shortcut: Some("Ctrl+C".to_string()),
            active: false,
            enabled: has_selection,
            action: EditorContextAction::Copy,
        },
        MenuRowSpec {
            id: "ctx_cut",
            label: "Cut",
            icon: MenuIconKind::Cut,
            shortcut: Some("Ctrl+X".to_string()),
            active: false,
            enabled: has_selection,
            action: EditorContextAction::Cut,
        },
        MenuRowSpec {
            id: "ctx_paste",
            label: "Paste",
            icon: MenuIconKind::Paste,
            shortcut: Some("Ctrl+V".to_string()),
            active: false,
            enabled: can_paste,
            action: EditorContextAction::Paste,
        },
    ];

    let inline_rows = [
        MenuRowSpec {
            id: "ctx_bold",
            label: "Bold",
            icon: MenuIconKind::Bold,
            shortcut: keybinds.bold.clone(),
            active: format_state.bold,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Inline(InlineFormat::Bold)),
        },
        MenuRowSpec {
            id: "ctx_italic",
            label: "Italic",
            icon: MenuIconKind::Italic,
            shortcut: keybinds.italic.clone(),
            active: format_state.italic,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Inline(InlineFormat::Italic)),
        },
        MenuRowSpec {
            id: "ctx_strike",
            label: "Strikethrough",
            icon: MenuIconKind::Strikethrough,
            shortcut: None,
            active: format_state.strikethrough,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Inline(
                InlineFormat::Strikethrough,
            )),
        },
        MenuRowSpec {
            id: "ctx_code",
            label: "Inline Code",
            icon: MenuIconKind::InlineCode,
            shortcut: keybinds.inline_code.clone(),
            active: format_state.inline_code,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Inline(
                InlineFormat::InlineCode,
            )),
        },
    ];

    let block_rows = [
        MenuRowSpec {
            id: "ctx_h1",
            label: "Heading 1",
            icon: MenuIconKind::Heading(1),
            shortcut: None,
            active: format_state.heading_level == Some(1),
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Block(BlockFormat::Heading1)),
        },
        MenuRowSpec {
            id: "ctx_h2",
            label: "Heading 2",
            icon: MenuIconKind::Heading(2),
            shortcut: None,
            active: format_state.heading_level == Some(2),
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Block(BlockFormat::Heading2)),
        },
        MenuRowSpec {
            id: "ctx_h3",
            label: "Heading 3",
            icon: MenuIconKind::Heading(3),
            shortcut: None,
            active: format_state.heading_level == Some(3),
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Block(BlockFormat::Heading3)),
        },
        MenuRowSpec {
            id: "ctx_bullet",
            label: "Bullet List",
            icon: MenuIconKind::BulletList,
            shortcut: None,
            active: format_state.bullet_list,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Block(BlockFormat::BulletList)),
        },
        MenuRowSpec {
            id: "ctx_numbered",
            label: "Numbered List",
            icon: MenuIconKind::NumberedList,
            shortcut: None,
            active: format_state.numbered_list,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Block(
                BlockFormat::NumberedList,
            )),
        },
        MenuRowSpec {
            id: "ctx_checklist",
            label: "Checklist",
            icon: MenuIconKind::Checklist,
            shortcut: keybinds.checklist.clone(),
            active: format_state.checklist,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Block(BlockFormat::Checklist)),
        },
        MenuRowSpec {
            id: "ctx_quote",
            label: "Blockquote",
            icon: MenuIconKind::Blockquote,
            shortcut: None,
            active: format_state.blockquote,
            enabled: true,
            action: EditorContextAction::Format(FormatPanelAction::Block(BlockFormat::Blockquote)),
        },
    ];

    div()
        .id("editor_context_menu")
        .size_full()
        .p(px(MENU_PAD))
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
        .children(
            clipboard_rows
                .into_iter()
                .map(|row| render_menu_row(row, palette, cb.clone())),
        )
        .child(menu_divider(palette))
        .children(
            inline_rows
                .into_iter()
                .map(|row| render_menu_row(row, palette, cb.clone())),
        )
        .child(menu_divider(palette))
        .children(
            block_rows
                .into_iter()
                .map(|row| render_menu_row(row, palette, cb.clone())),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_context_menu_height() {
        // 2*5 + 14*26 + 2*9 + 15*1 = 10 + 364 + 18 + 15 = 407
        assert!((compute_context_menu_height() - 407.0).abs() < 0.01);
        assert!((CONTEXT_MENU_HEIGHT - 407.0).abs() < 0.01);
    }

    #[test]
    fn test_context_menu_keybinds_from_keybinds() {
        let mut kb = Keybinds::default();
        kb.format_bold = "Ctrl+B".to_string();
        kb.format_italic = "  Ctrl+I  ".to_string();
        kb.format_code = "   ".to_string();
        kb.toggle_checklist = "".to_string();

        let extracted = ContextMenuKeybinds::from_keybinds(&kb);
        assert_eq!(extracted.bold.as_deref(), Some("Ctrl+B"));
        assert_eq!(extracted.italic.as_deref(), Some("Ctrl+I"));
        assert_eq!(extracted.inline_code, None);
        assert_eq!(extracted.checklist, None);
    }
}
