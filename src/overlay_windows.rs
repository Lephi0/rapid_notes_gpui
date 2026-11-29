use crate::format_panel::{render_selection_format_panel_contents, FormatPanelAction};
use crate::markdown::SelectionFormatState;
use gpui::{App, Context, IntoElement, ParentElement, Render, Window};
use gpui_glass_ui::{glass_overlay_surface_container, GlassStyle};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FormatPanelOverlayState {
    pub glass_style: GlassStyle,
    pub format_state: SelectionFormatState,
}

pub struct FormatPanelOverlayView {
    state: FormatPanelOverlayState,
    on_action: Rc<dyn Fn(FormatPanelAction, &mut App)>,
}

impl FormatPanelOverlayView {
    pub fn new(
        state: FormatPanelOverlayState,
        on_action: impl Fn(FormatPanelAction, &mut App) + 'static,
    ) -> Self {
        Self {
            state,
            on_action: Rc::new(on_action),
        }
    }

    pub fn update_state(&mut self, state: FormatPanelOverlayState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }
}

impl Render for FormatPanelOverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.glass_style.palette();
        let on_action = self.on_action.clone();
        glass_overlay_surface_container(&self.state.glass_style).child(
            render_selection_format_panel_contents(
                self.state.format_state,
                palette,
                move |action, _, cx| {
                    on_action(action, cx);
                },
            ),
        )
    }
}
