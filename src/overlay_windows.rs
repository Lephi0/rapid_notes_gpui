use crate::format_panel::{
    render_editor_context_menu_contents, ContextMenuKeybinds, EditorContextAction,
};
use crate::markdown::SelectionFormatState;
use gpui::{App, Context, IntoElement, ParentElement, Render, Styled, Window, div, px};
use gpui_glass_ui::{overlay_glass_style, GlassStyle};
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenuOverlayState {
    pub glass_style: GlassStyle,
    pub format_state: SelectionFormatState,
    pub has_selection: bool,
    pub can_paste: bool,
    pub keybinds: ContextMenuKeybinds,
}

pub struct ContextMenuOverlayView {
    state: ContextMenuOverlayState,
    on_action: Rc<dyn Fn(EditorContextAction, &mut App)>,
}

impl ContextMenuOverlayView {
    pub fn new(
        state: ContextMenuOverlayState,
        on_action: impl Fn(EditorContextAction, &mut App) + 'static,
    ) -> Self {
        Self {
            state,
            on_action: Rc::new(on_action),
        }
    }

    pub fn update_state(&mut self, state: ContextMenuOverlayState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }
}

impl Render for ContextMenuOverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let ov_style = overlay_glass_style(&self.state.glass_style);
        let palette = self.state.glass_style.palette();
        let on_action = self.on_action.clone();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(ov_style.fill_color())
            .rounded(px(ov_style.corner_radius))
            .overflow_hidden()
            .child(render_editor_context_menu_contents(
                self.state.format_state,
                self.state.has_selection,
                self.state.can_paste,
                &self.state.keybinds,
                palette,
                move |action, _, cx| {
                    on_action(action, cx);
                },
            ))
    }
}
