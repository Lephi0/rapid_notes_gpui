use crate::markdown::{BlockFormat, InlineFormat, SelectionFormatState};
use gpui::{
    AnyElement, App, Bounds, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    PathBuilder, Point, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    fill, point, px, size,
};
use gpui_glass_ui::{GlassPalette, ui_font, with_alpha};
use std::rc::Rc;

pub const SELECTION_PANEL_WIDTH: f32 = 314.0;
pub const SELECTION_PANEL_HEIGHT: f32 = 36.0;
const SELECTION_PANEL_GAP: f32 = 6.0;
const SELECTION_PANEL_MARGIN: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatPanelAction {
    Inline(InlineFormat),
    Block(BlockFormat),
}

/// Computes the editor-local `(x, y)` top-left position for the floating selection panel.
/// Prefers placing above the selection, flips below when near the top edge, and clamps inside
/// the editor viewport.
pub fn compute_selection_panel_pos(
    sel_min_x: f32,
    sel_max_x: f32,
    sel_top_y: f32,
    sel_bottom_y: f32,
    view_w: f32,
    view_h: f32,
    panel_w: f32,
    panel_h: f32,
) -> (f32, f32) {
    let max_x = (view_w - panel_w - SELECTION_PANEL_MARGIN).max(SELECTION_PANEL_MARGIN);
    let max_y = (view_h - panel_h - SELECTION_PANEL_MARGIN).max(SELECTION_PANEL_MARGIN);

    let center_x = (sel_min_x + sel_max_x) * 0.5 - panel_w * 0.5;
    let x = center_x.clamp(SELECTION_PANEL_MARGIN, max_x);

    let above_y = sel_top_y - panel_h - SELECTION_PANEL_GAP;
    let below_y = sel_bottom_y + SELECTION_PANEL_GAP;
    let y = if above_y >= SELECTION_PANEL_MARGIN {
        above_y.min(max_y)
    } else if below_y + panel_h <= view_h - SELECTION_PANEL_MARGIN {
        below_y.max(SELECTION_PANEL_MARGIN)
    } else {
        (view_h - panel_h - 6.0).clamp(SELECTION_PANEL_MARGIN, max_y)
    };

    (x, y)
}

#[derive(Clone, Copy)]
enum FormatIconKind {
    Italic,
    InlineCode,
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

fn format_icon(kind: FormatIconKind, color: Hsla) -> AnyElement {
    canvas(
        move |_, _, _| {},
        move |rect, _, window, _| {
            let c = rect.center();
            let rw = f32::from(rect.size.width);
            let rh = f32::from(rect.size.height);
            let s = (rw.min(rh) / 14.0).max(0.5);
            let pt = |dx: f32, dy: f32| point(c.x + px(dx * s), c.y + px(dy * s));

            match kind {
                FormatIconKind::Italic => {
                    stroke_line(window, pt(-0.8, -4.2), pt(3.2, -4.2), 1.4 * s, color);
                    stroke_line(window, pt(1.3, -4.2), pt(-1.3, 4.2), 1.45 * s, color);
                    stroke_line(window, pt(-3.2, 4.2), pt(0.8, 4.2), 1.4 * s, color);
                }
                FormatIconKind::InlineCode => {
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
                FormatIconKind::BulletList => {
                    for dy in [-3.4_f32, 0.0, 3.4] {
                        fill_circle(window, pt(-4.2, dy), 1.05 * s, color);
                        stroke_line(window, pt(-1.4, dy), pt(4.8, dy), 1.35 * s, color);
                    }
                }
                FormatIconKind::NumberedList => {
                    // Mini numeric ticks on left + three list lines
                    stroke_line(window, pt(-4.2, -4.4), pt(-4.2, -2.2), 1.2 * s, color);
                    stroke_line(window, pt(-5.0, -0.8), pt(-3.4, -0.8), 1.15 * s, color);
                    stroke_line(window, pt(-5.0, 0.8), pt(-3.4, 0.8), 1.15 * s, color);
                    stroke_line(window, pt(-5.0, 3.4), pt(-3.4, 3.4), 1.15 * s, color);
                    for dy in [-3.4_f32, 0.0, 3.4] {
                        stroke_line(window, pt(-1.2, dy), pt(4.8, dy), 1.35 * s, color);
                    }
                }
                FormatIconKind::Checklist => {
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
                FormatIconKind::Blockquote => {
                    stroke_line(window, pt(-4.4, -4.2), pt(-4.4, 4.2), 2.0 * s, color);
                    stroke_line(window, pt(-1.2, -3.2), pt(4.8, -3.2), 1.35 * s, color);
                    stroke_line(window, pt(-1.2, 0.0), pt(4.8, 0.0), 1.35 * s, color);
                    stroke_line(window, pt(-1.2, 3.2), pt(3.2, 3.2), 1.35 * s, color);
                }
            }
        },
    )
    .size(px(14.0))
    .flex_shrink_0()
    .into_any_element()
}

fn panel_button(
    id: &'static str,
    width: f32,
    active: bool,
    palette: GlassPalette,
    action: FormatPanelAction,
    on_action: Rc<dyn Fn(FormatPanelAction, &mut Window, &mut App)>,
    content: impl FnOnce(Hsla) -> AnyElement,
) -> AnyElement {
    let fg = if active {
        palette.accent_fill
    } else {
        palette.secondary_text
    };
    let bg = if active {
        with_alpha(palette.accent_fill, if palette.is_light { 0.18 } else { 0.28 })
    } else {
        gpui::transparent_black()
    };
    let hover_bg = if active {
        with_alpha(palette.accent_fill, if palette.is_light { 0.26 } else { 0.36 })
    } else {
        palette.icon_button_hover_fill
    };
    let pressed_bg = palette.icon_button_pressed_fill;
    let hover_fg = if active {
        palette.accent_fill
    } else {
        palette.primary_text
    };

    div()
        .id(SharedString::from(id))
        .w(px(width))
        .h(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(6.0))
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .active(move |s| s.bg(pressed_bg))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_action(action, window, cx);
        })
        .child(content(fg))
        .into_any_element()
}

fn panel_divider(palette: GlassPalette) -> AnyElement {
    div()
        .w(px(1.0))
        .h(px(16.0))
        .mx(px(2.0))
        .flex_shrink_0()
        .bg(palette.control_stroke)
        .into_any_element()
}

/// Renders the selection format toolbar contents inside a native Acrylic overlay window.
pub fn render_selection_format_panel_contents(
    state: SelectionFormatState,
    palette: GlassPalette,
    on_action: impl Fn(FormatPanelAction, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let cb: Rc<dyn Fn(FormatPanelAction, &mut Window, &mut App)> = Rc::new(on_action);

    let bold_btn = panel_button(
        "fmt_bold",
        24.0,
        state.bold,
        palette,
        FormatPanelAction::Inline(InlineFormat::Bold),
        cb.clone(),
        |fg| {
            div()
                .font(ui_font(true))
                .text_size(px(12.0))
                .text_color(fg)
                .child("B")
                .into_any_element()
        },
    );

    let italic_btn = panel_button(
        "fmt_italic",
        24.0,
        state.italic,
        palette,
        FormatPanelAction::Inline(InlineFormat::Italic),
        cb.clone(),
        |fg| format_icon(FormatIconKind::Italic, fg),
    );

    let strike_btn = panel_button(
        "fmt_strike",
        24.0,
        state.strikethrough,
        palette,
        FormatPanelAction::Inline(InlineFormat::Strikethrough),
        cb.clone(),
        |fg| {
            div()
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
                        .text_color(fg)
                        .child("S"),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(1.5))
                        .right(px(1.5))
                        .top(px(6.5))
                        .h(px(1.2))
                        .bg(fg),
                )
                .into_any_element()
        },
    );

    let code_btn = panel_button(
        "fmt_code",
        24.0,
        state.inline_code,
        palette,
        FormatPanelAction::Inline(InlineFormat::InlineCode),
        cb.clone(),
        |fg| format_icon(FormatIconKind::InlineCode, fg),
    );

    let h1_btn = panel_button(
        "fmt_h1",
        26.0,
        state.heading_level == Some(1),
        palette,
        FormatPanelAction::Block(BlockFormat::Heading1),
        cb.clone(),
        |fg| {
            div()
                .font(ui_font(true))
                .text_size(px(11.0))
                .text_color(fg)
                .child("H1")
                .into_any_element()
        },
    );

    let h2_btn = panel_button(
        "fmt_h2",
        26.0,
        state.heading_level == Some(2),
        palette,
        FormatPanelAction::Block(BlockFormat::Heading2),
        cb.clone(),
        |fg| {
            div()
                .font(ui_font(true))
                .text_size(px(11.0))
                .text_color(fg)
                .child("H2")
                .into_any_element()
        },
    );

    let h3_btn = panel_button(
        "fmt_h3",
        26.0,
        state.heading_level == Some(3),
        palette,
        FormatPanelAction::Block(BlockFormat::Heading3),
        cb.clone(),
        |fg| {
            div()
                .font(ui_font(true))
                .text_size(px(11.0))
                .text_color(fg)
                .child("H3")
                .into_any_element()
        },
    );

    let bullet_btn = panel_button(
        "fmt_bullet",
        24.0,
        state.bullet_list,
        palette,
        FormatPanelAction::Block(BlockFormat::BulletList),
        cb.clone(),
        |fg| format_icon(FormatIconKind::BulletList, fg),
    );

    let numbered_btn = panel_button(
        "fmt_numbered",
        24.0,
        state.numbered_list,
        palette,
        FormatPanelAction::Block(BlockFormat::NumberedList),
        cb.clone(),
        |fg| format_icon(FormatIconKind::NumberedList, fg),
    );

    let checklist_btn = panel_button(
        "fmt_checklist",
        24.0,
        state.checklist,
        palette,
        FormatPanelAction::Block(BlockFormat::Checklist),
        cb.clone(),
        |fg| format_icon(FormatIconKind::Checklist, fg),
    );

    let quote_btn = panel_button(
        "fmt_quote",
        24.0,
        state.blockquote,
        palette,
        FormatPanelAction::Block(BlockFormat::Blockquote),
        cb,
        |fg| format_icon(FormatIconKind::Blockquote, fg),
    );

    div()
        .id("selection_edit_panel")
        .size_full()
        .px(px(5.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .child(bold_btn)
        .child(italic_btn)
        .child(strike_btn)
        .child(code_btn)
        .child(panel_divider(palette))
        .child(h1_btn)
        .child(h2_btn)
        .child(h3_btn)
        .child(panel_divider(palette))
        .child(bullet_btn)
        .child(numbered_btn)
        .child(checklist_btn)
        .child(quote_btn)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_selection_panel_pos_above_below_and_clamped() {
        // Places above selection when there is plenty of headroom.
        let (x, y) = compute_selection_panel_pos(
            120.0,
            240.0,
            100.0,
            122.0,
            500.0,
            350.0,
            SELECTION_PANEL_WIDTH,
            SELECTION_PANEL_HEIGHT,
        );
        assert!((x - (180.0 - SELECTION_PANEL_WIDTH * 0.5)).abs() < 0.01);
        assert!((y - (100.0 - SELECTION_PANEL_HEIGHT - SELECTION_PANEL_GAP)).abs() < 0.01);

        // Flips below selection when selection is near top edge.
        let (_, y_below) = compute_selection_panel_pos(
            100.0,
            200.0,
            6.0,
            28.0,
            500.0,
            350.0,
            SELECTION_PANEL_WIDTH,
            SELECTION_PANEL_HEIGHT,
        );
        assert!((y_below - (28.0 + SELECTION_PANEL_GAP)).abs() < 0.01);

        // Clamps horizontally near left and right edges.
        let (x_left, _) = compute_selection_panel_pos(
            0.0,
            20.0,
            100.0,
            120.0,
            500.0,
            350.0,
            SELECTION_PANEL_WIDTH,
            SELECTION_PANEL_HEIGHT,
        );
        assert!((x_left - SELECTION_PANEL_MARGIN).abs() < 0.01);

        let (x_right, _) = compute_selection_panel_pos(
            480.0,
            500.0,
            100.0,
            120.0,
            500.0,
            350.0,
            SELECTION_PANEL_WIDTH,
            SELECTION_PANEL_HEIGHT,
        );
        assert!(
            (x_right - (500.0 - SELECTION_PANEL_WIDTH - SELECTION_PANEL_MARGIN)).abs() < 0.01
        );

        // Full-viewport selection (no room above or below) docks cleanly near bottom.
        let (x_full, y_full) = compute_selection_panel_pos(
            0.0,
            480.0,
            0.0,
            345.0,
            500.0,
            350.0,
            SELECTION_PANEL_WIDTH,
            SELECTION_PANEL_HEIGHT,
        );
        assert!((x_full - (240.0 - SELECTION_PANEL_WIDTH * 0.5)).abs() < 0.01);
        assert!((y_full - (350.0 - SELECTION_PANEL_HEIGHT - 6.0)).abs() < 0.01);
    }
}
