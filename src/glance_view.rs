use crate::markdown::StyledMarkdownLine;
use gpui::{
    AnyElement, App, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    Keystroke, ParentElement, Render, ScrollDelta, ScrollEvent, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledText, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_glass_ui::{
    editor_font, glass_surface_container, rgba_u8, ui_font, with_alpha, GlassIcon, GlassIconButton,
    GlassIconKind, GlassStyle,
};
use std::rc::Rc;

#[derive(Debug, Clone)]
pub enum GlanceAction {
    SelectCard(usize),
    CreateNewNote,
    OpenNoteAppearance(usize),
    CopyNote(usize),
    DeleteNote(usize),
    Dismiss,
    KeyDown(Keystroke),
    Scroll { delta_y: f32 },
    HoverChanged { card_idx: usize, hovered: bool },
}

#[derive(Clone)]
pub enum GlanceCardKind {
    Note {
        note_idx: usize,
        rel_time: String,
        is_active: bool,
        is_empty: bool,
        words: usize,
        chars: usize,
        lines: Vec<(SharedString, StyledMarkdownLine)>,
    },
    NewNote,
}

#[derive(Clone)]
pub struct GlanceCardState {
    pub card_idx: usize,
    pub kind: GlanceCardKind,
    pub glass_style: GlassStyle,
    pub editor_font: String,
    pub editor_font_size: f32,
    pub is_kb_selected: bool,
    pub is_hovered: bool,
}

/// Renders a single At-a-Glance card using the exact same `glass_surface_container`
/// shader/pattern/tint surface as the opened note window.
pub fn render_glance_card_surface(
    state: &GlanceCardState,
    top_bar_height: f32,
    bottom_bar_height: f32,
    on_action: Rc<dyn Fn(GlanceAction, &mut App)>,
) -> Stateful<gpui::Div> {
    let p = state.glass_style.palette();
    let card_idx = state.card_idx;
    let is_highlighted = state.is_hovered || state.is_kb_selected;

    let body: AnyElement = match &state.kind {
        GlanceCardKind::Note {
            note_idx,
            rel_time,
            is_active,
            is_empty,
            words,
            chars,
            lines,
        } => {
            let note_idx = *note_idx;
            let is_active = *is_active;
            let preview_el: AnyElement = if *is_empty {
                div()
                    .font(editor_font(&state.editor_font, false, false))
                    .text_size(px(state.editor_font_size))
                    .text_color(p.muted_text)
                    .child("Empty note")
                    .into_any_element()
            } else {
                let line_els = lines.iter().map(|(line_text, styled)| {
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
                                StyledText::new(line_text.clone()).with_runs(styled.runs.clone()),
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

            let on_appear = on_action.clone();
            let on_copy = on_action.clone();
            let on_del = on_action.clone();

            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .h(px(top_bar_height))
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
                                .child(format!("#{} · {}", note_idx + 1, rel_time)),
                        )
                        .when(state.is_hovered, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        GlassIconButton::new(
                                            SharedString::from(format!("g_appear_{note_idx}")),
                                            GlassIconKind::Layers,
                                            p,
                                        )
                                        .size(28.0)
                                        .icon_size(14.0)
                                        .tooltip("Note Appearance")
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            on_appear(
                                                GlanceAction::OpenNoteAppearance(note_idx),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(
                                        GlassIconButton::new(
                                            SharedString::from(format!("g_copy_{note_idx}")),
                                            GlassIconKind::Copy,
                                            p,
                                        )
                                        .size(28.0)
                                        .icon_size(14.0)
                                        .tooltip("Copy Note")
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            on_copy(GlanceAction::CopyNote(note_idx), cx);
                                        }),
                                    )
                                    .child(
                                        GlassIconButton::new(
                                            SharedString::from(format!("g_del_{note_idx}")),
                                            GlassIconKind::Trash,
                                            p,
                                        )
                                        .size(28.0)
                                        .icon_size(14.0)
                                        .danger(true)
                                        .tooltip("Delete Note")
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            on_del(GlanceAction::DeleteNote(note_idx), cx);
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
                        .px(px(32.0))
                        .py(px(8.0))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(preview_el),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(bottom_bar_height))
                        .px(px(14.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(if state.is_hovered {
                            div()
                                .font(ui_font(false))
                                .text_size(px(11.0))
                                .text_color(p.muted_text)
                                .child(format!("{words}w · {chars}c"))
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
                )
                .into_any_element()
        }
        GlanceCardKind::NewNote => {
            let badge_bg = with_alpha(p.accent_fill, if state.is_hovered { 0.22 } else { 0.14 });
            let badge_border =
                with_alpha(p.accent_fill, if state.is_hovered { 0.65 } else { 0.35 });
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.0))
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
                )
                .into_any_element()
        }
    };

    let is_new_note = matches!(state.kind, GlanceCardKind::NewNote);
    let on_hover = on_action.clone();
    let on_click = on_action;

    glass_surface_container(&state.glass_style)
        .id(SharedString::from(format!("glance_card_{card_idx}")))
        .cursor_pointer()
        .on_hover(move |hovered, _, cx| {
            on_hover(
                GlanceAction::HoverChanged {
                    card_idx,
                    hovered: *hovered,
                },
                cx,
            );
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            if is_new_note {
                on_click(GlanceAction::CreateNewNote, cx);
            } else {
                on_click(GlanceAction::SelectCard(card_idx), cx);
            }
        })
        .child(body)
        .when(is_highlighted, |el| {
            el.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(state.glass_style.corner_radius))
                    .border_2()
                    .border_color(with_alpha(p.accent_fill, 0.92)),
            )
        })
}

fn scroll_delta_y(event: &ScrollEvent) -> f32 {
    match event.delta {
        ScrollDelta::Lines(p) => -p.y * 64.0,
        ScrollDelta::Pixels(p) => -f32::from(p.y),
    }
}

/// Secondary native Acrylic card window rendered in the At-a-Glance view.
pub struct GlanceCardWindowView {
    focus_handle: FocusHandle,
    state: GlanceCardState,
    top_bar_height: f32,
    bottom_bar_height: f32,
    on_action: Rc<dyn Fn(GlanceAction, &mut App)>,
}

impl GlanceCardWindowView {
    pub fn new(
        state: GlanceCardState,
        top_bar_height: f32,
        bottom_bar_height: f32,
        on_action: impl Fn(GlanceAction, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            state,
            top_bar_height,
            bottom_bar_height,
            on_action: Rc::new(on_action),
        }
    }

    pub fn sync_state(&mut self, state: GlanceCardState, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }
}

impl Focusable for GlanceCardWindowView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GlanceCardWindowView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let on_key = self.on_action.clone();
        let on_scroll = self.on_action.clone();
        render_glance_card_surface(
            &self.state,
            self.top_bar_height,
            self.bottom_bar_height,
            self.on_action.clone(),
        )
        .track_focus(&self.focus_handle)
        .capture_key_down(move |ev: &KeyDownEvent, _, cx| {
            on_key(GlanceAction::KeyDown(ev.keystroke.clone()), cx);
            cx.stop_propagation();
        })
        .on_scroll(move |ev: &ScrollEvent, _, cx| {
            on_scroll(
                GlanceAction::Scroll {
                    delta_y: scroll_delta_y(ev),
                },
                cx,
            );
            cx.stop_propagation();
        })
    }
}

/// Completely transparent work-area backdrop behind the floating Acrylic cards.
/// Captures clicks outside any card, keyboard navigation, and wheel scrolling, and paints the scrollbar pill.
pub struct GlanceBackdropView {
    focus_handle: FocusHandle,
    is_light: bool,
    show_scrollbar: bool,
    scroll_ratio: f32,
    thumb_fraction: f32,
    on_action: Rc<dyn Fn(GlanceAction, &mut App)>,
}

impl GlanceBackdropView {
    pub fn new(
        is_light: bool,
        show_scrollbar: bool,
        scroll_ratio: f32,
        thumb_fraction: f32,
        on_action: impl Fn(GlanceAction, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            is_light,
            show_scrollbar,
            scroll_ratio,
            thumb_fraction,
            on_action: Rc::new(on_action),
        }
    }

    pub fn sync_scrollbar(
        &mut self,
        is_light: bool,
        show_scrollbar: bool,
        scroll_ratio: f32,
        thumb_fraction: f32,
        cx: &mut Context<Self>,
    ) {
        if self.is_light != is_light
            || self.show_scrollbar != show_scrollbar
            || (self.scroll_ratio - scroll_ratio).abs() > 0.001
            || (self.thumb_fraction - thumb_fraction).abs() > 0.001
        {
            self.is_light = is_light;
            self.show_scrollbar = show_scrollbar;
            self.scroll_ratio = scroll_ratio;
            self.thumb_fraction = thumb_fraction;
            cx.notify();
        }
    }
}

impl Focusable for GlanceBackdropView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GlanceBackdropView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let on_dismiss = self.on_action.clone();
        let on_key = self.on_action.clone();
        let on_scroll = self.on_action.clone();

        let win_h = f32::from(window.viewport_size().height);
        let scrollbar_el = if self.show_scrollbar {
            let track_pad = 16.0_f32;
            let track_h = (win_h - track_pad * 2.0).max(40.0);
            let thumb_h = (self.thumb_fraction * track_h).clamp(36.0, track_h);
            let thumb_top = track_pad + self.scroll_ratio.clamp(0.0, 1.0) * (track_h - thumb_h);
            let thumb_color = if self.is_light {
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
                    .bg(thumb_color),
            )
        } else {
            None
        };

        div()
            .id("glance_native_backdrop")
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .capture_key_down(move |ev: &KeyDownEvent, _, cx| {
                on_key(GlanceAction::KeyDown(ev.keystroke.clone()), cx);
                cx.stop_propagation();
            })
            .on_scroll(move |ev: &ScrollEvent, _, cx| {
                on_scroll(
                    GlanceAction::Scroll {
                        delta_y: scroll_delta_y(ev),
                    },
                    cx,
                );
                cx.stop_propagation();
            })
            .on_click(move |_, _, cx| {
                on_dismiss(GlanceAction::Dismiss, cx);
            })
            .when_some(scrollbar_el, |el, sb| el.child(sb))
    }
}
